use bevy::prelude::*;
use bevy::render::render_resource::PollType;
use bevy::render::renderer::RenderDevice;
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use std::time::Duration;

pub fn capture(app: &mut App, target: &Handle<Image>) -> Image {
    let (sender, receiver) = std::sync::mpsc::channel();
    app.world_mut()
        .spawn(Screenshot::image(target.clone()))
        .observe(move |frame: On<ScreenshotCaptured>| {
            sender.send(frame.image.clone()).unwrap();
        });
    for _ in 0..50 {
        app.update();
        fence(app);
        if let Ok(frame) = receiver.try_recv() {
            return frame;
        }
    }
    panic!("GPU did not return the requested frame");
}

pub fn fence(app: &App) {
    app.world()
        .resource::<RenderDevice>()
        .wgpu_device()
        .poll(PollType::Wait {
            submission_index: None,
            timeout: Some(Duration::from_secs(5)),
        })
        .unwrap();
}
