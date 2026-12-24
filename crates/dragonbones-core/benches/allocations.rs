//! 方案 B 基线：用计数 allocator 量化「加载」与「每帧推进」的分配次数。
//!
//! 这是 harness=false 的普通程序，`cargo bench -p dragonbones-core --bench allocations`
//! 直接打印表格；不做 criterion 计时（时间数字由 `baseline.rs` / `advance.rs` 提供）。
//!
//! 指标：
//! - `parse`: 一次 `serde_json::from_str` + `ObjectDataParser` 全量解析；
//! - `build`: 一次 `build_armature` + `parse_texture_atlas_data`；
//! - `advance/frame`: 稳态下 `BaseFactory::advance_time(1/60)` 每帧的分配次数/字节；
//! - `cache24_live_B` 记录开启缓存和预热 600 帧期间的堆申请净增量。
//! - 遮罩测试分别计数重复添加、单骨切换两帧、清空后重新添加子树。
//! - `load_all`: 29 套 assets 全量解析（demo 启动路径）。

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use dragonbones_core::factory::BaseFactory;
use dragonbones_core::parser::ObjectDataParser;
use serde_json::Value;

struct CountingAlloc;

static ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);
static FREED_BYTES: AtomicUsize = AtomicUsize::new(0);
static ALLOC_BYTES: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        ALLOC_BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        FREED_BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        ALLOC_BYTES.fetch_add(new_size.saturating_sub(layout.size()), Ordering::Relaxed);
        FREED_BYTES.fetch_add(layout.size().saturating_sub(new_size), Ordering::Relaxed);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAlloc = CountingAlloc;

fn reset() {
    FREED_BYTES.store(0, Ordering::Relaxed);
    ALLOC_COUNT.store(0, Ordering::Relaxed);
    ALLOC_BYTES.store(0, Ordering::Relaxed);
}

fn counts() -> (usize, usize) {
    (
        ALLOC_COUNT.load(Ordering::Relaxed),
        ALLOC_BYTES.load(Ordering::Relaxed),
    )
}

fn measure(mut f: impl FnMut()) -> (usize, usize) {
    reset();
    f();
    counts()
}

const DT: f64 = 1.0 / 60.0;

fn measure_parse(rig: &common::Rig) -> (usize, usize) {
    measure(|| {
        let value: Value = serde_json::from_str(&rig.ske_text).expect("ske JSON");
        let mut parser = ObjectDataParser::new();
        let data = parser.parse_dragon_bones_data(&value, 1.0);
        std::hint::black_box(data);
    })
}

fn measure_build(rig: &common::Rig) -> (usize, usize) {
    measure(|| {
        let mut factory = BaseFactory::new();
        let data = factory
            .parse_dragon_bones_data(&rig.ske, rig.spec.ske_stem)
            .expect("parse ske");
        assert!(factory.parse_texture_atlas_data(&rig.tex, rig.spec.ske_stem));
        let idx = factory
            .build_armature(
                rig.spec.armature_name,
                rig.spec.ske_stem,
                "",
                rig.spec.ske_stem,
                Box::new(dragonbones_core::armature::NullArmatureProxy::new()),
            )
            .expect("build armature");
        std::hint::black_box((data, idx, factory));
    })
}

fn measure_advance(rig: &common::Rig, frames: usize) -> (usize, usize, f64) {
    let (mut factory, idx) = common::build_fixture(rig);
    common::attach_and_play(&mut factory, idx, rig.spec.animation);
    for _ in 0..16 {
        factory.advance_time(DT);
    }
    let started = Instant::now();
    let (allocs, bytes) = measure(|| {
        for _ in 0..frames {
            factory.advance_time(DT);
        }
    });
    let elapsed = started.elapsed().as_secs_f64();
    std::hint::black_box(&factory);
    (allocs, bytes, elapsed)
}

// The cold sample includes the first evaluation that creates the timeline axes.
// Keep the cache initialization and warm-up separate from steady-state counts.
fn measure_playback(rig: &common::Rig, nested: bool) -> (usize, usize, isize) {
    let (mut factory, idx) = common::build_fixture(rig);
    let root = factory.root_clock();
    let clock = if nested {
        let child = factory.create_clock(0.0);
        factory.attach_clock(root, child).unwrap();
        child
    } else {
        root
    };
    factory.attach_armature(clock, idx).unwrap();
    let (cold, _) = measure(|| {
        factory
            .armature_mut(idx)
            .animation
            .goto_and_play_by_time(rig.spec.animation, 0.0, 0)
            .unwrap();
        factory.advance_time(DT);
    });
    reset();
    if !nested {
        factory.set_armature_cache_frame_rate(idx, 24.0);
    }
    let mut advance = || {
        for _ in 0..600 {
            factory.advance_time(DT);
        }
    };
    advance();
    let live =
        ALLOC_BYTES.load(Ordering::Relaxed) as isize - FREED_BYTES.load(Ordering::Relaxed) as isize;
    let (warm, _) = measure(advance);
    std::hint::black_box(&factory);
    (cold, warm, live)
}

// Subtract deallocations over this interval to measure live requested heap
// bytes. Asset parsing and dynamic allocator overhead are outside the metric.
fn active_bytes_per_instance(rig: &common::Rig) -> usize {
    const INSTANCES: usize = 100;
    let mut factory = BaseFactory::new();
    let key = rig.spec.ske_stem;
    factory.parse_dragon_bones_data(&rig.ske, key).unwrap();
    assert!(factory.parse_texture_atlas_data(&rig.tex, key));
    reset();
    for _ in 0..INSTANCES {
        let idx = factory
            .build_armature(
                rig.spec.armature_name,
                key,
                "",
                key,
                Box::new(dragonbones_core::armature::NullArmatureProxy::new()),
            )
            .unwrap();
        common::attach_and_play(&mut factory, idx, rig.spec.animation);
    }
    for _ in 0..16 {
        factory.advance_time(DT);
    }
    (ALLOC_BYTES.load(Ordering::Relaxed) - FREED_BYTES.load(Ordering::Relaxed)) / INSTANCES
}

fn main() {
    println!("== per-rig (allocations per operation) ==");
    println!(
        "{:<14} {:>8} {:>10} {:>8} {:>10} {:>9} {:>9} {:>8} {:>10}",
        "rig",
        "parse_n",
        "parse_B",
        "build_n",
        "build_B",
        "adv_n/600",
        "adv_B/600",
        "adv_µs/f",
        "live_B/rig"
    );
    for spec in common::RIGS {
        let rig = common::load_rig(spec);
        let (parse_n, parse_b) = measure_parse(&rig);
        let (build_n, build_b) = measure_build(&rig);
        let (adv_n, adv_b, elapsed) = measure_advance(&rig, 600);
        println!(
            "{:<14} {:>8} {:>10} {:>8} {:>10} {:>9} {:>9} {:>8.2} {:>10}",
            spec.name,
            parse_n,
            parse_b,
            build_n,
            build_b,
            adv_n,
            adv_b,
            elapsed * 1e6 / 600.0,
            active_bytes_per_instance(&rig)
        );
    }

    println!("\n== playback allocations (cold start, then 600 warm frames) ==");
    for spec in common::RIGS {
        let rig = common::load_rig(spec);
        let (first, cached, live) = measure_playback(&rig, false);
        let (_, nested, _) = measure_playback(&rig, true);
        println!(
            "{:<14} play+first={first}   cache24/600={cached}   cache24_live_B={live}   nested_clock/600={nested}",
            spec.name
        );
    }

    println!("\n== mask allocations per operation (toggle includes two ticks) ==");
    for spec in common::RIGS {
        let mut playback = common::MaskPlayback::new(&common::load_rig(spec));
        playback.toggle();
        let (repeat, _) = measure(|| playback.readd());
        let (toggle, _) = measure(|| playback.toggle());
        let (rebuild, _) = measure(|| playback.rebuild());
        println!(
            "{:<14} repeat_add={repeat}   toggle={toggle}   rebuild={rebuild}",
            spec.name
        );
    }

    println!("\n== batch load (29 assets) ==");
    let assets = common::load_assets();
    let (allocs, bytes) = measure(|| {
        for asset in &assets {
            let value: Value = serde_json::from_str(&asset.text).expect("assets ske JSON");
            let mut parser = ObjectDataParser::new();
            std::hint::black_box(parser.parse_dragon_bones_data(&value, 1.0));
        }
    });
    println!(
        "load_all: {} rigs, {allocs} allocs, {bytes} bytes ({} B/rig)",
        assets.len(),
        bytes / assets.len()
    );
}
