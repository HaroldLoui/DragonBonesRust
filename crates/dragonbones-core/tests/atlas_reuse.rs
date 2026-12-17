use dragonbones_core::{model::TextureAtlasData, parser::ObjectDataParser};
use serde_json::{Value, json};

fn next_page(parser: &mut ObjectDataParser) -> Option<String> {
    let mut page = TextureAtlasData::default();
    parser
        .parse_texture_atlas_data(&Value::Null, &mut page, 1.0)
        .then_some(page.name)
}

#[test]
fn new_asset_restarts_a_partially_consumed_page_sequence() {
    let mut parser = ObjectDataParser::new();
    let a = json!({"version":"5.5","textureAtlas":[{"name":"one"},{"name":"two"}]});
    let b = json!({"version":"5.5","textureAtlas":[{"name":"new"}]});
    parser.parse_dragon_bones_data(&a, 1.0).unwrap();
    assert_eq!(next_page(&mut parser).as_deref(), Some("one"));
    parser.parse_dragon_bones_data(&b, 1.0).unwrap();
    assert_eq!(next_page(&mut parser).as_deref(), Some("new"));
    assert_eq!(next_page(&mut parser), None);
}

#[test]
fn absent_or_invalid_asset_does_not_expose_previous_pages() {
    let mut parser = ObjectDataParser::new();
    let old = json!({"version":"5.5","textureAtlas":[{"name":"old"}]});
    parser.parse_dragon_bones_data(&old, 1.0).unwrap();
    parser
        .parse_dragon_bones_data(&json!({"version":"5.5"}), 1.0)
        .unwrap();
    assert_eq!(next_page(&mut parser), None);

    parser.parse_dragon_bones_data(&old, 1.0).unwrap();
    assert!(parser.parse_dragon_bones_data(&json!({}), 1.0).is_none());
    assert_eq!(next_page(&mut parser), None);

    parser.parse_dragon_bones_data(&old, 1.0).unwrap();
    assert!(
        parser
            .parse_binary_dragon_bones_data(b"truncated", 1.0)
            .is_none()
    );
    assert_eq!(next_page(&mut parser), None);
}

#[test]
fn explicit_atlas_does_not_consume_embedded_pages() {
    let mut parser = ObjectDataParser::new();
    let input = json!({
        "version":"5.5",
        "armature":[],
        "textureAtlas":[null, {"name":"first"}, null, {"name":"second"}, null]
    });
    parser.parse_dragon_bones_data(&input, 1.0).unwrap();
    assert_eq!(next_page(&mut parser).as_deref(), Some("first"));
    let mut external = TextureAtlasData::default();
    assert!(parser.parse_texture_atlas_data(&json!({"name":"explicit"}), &mut external, 1.0));
    assert_eq!(external.name, "explicit");
    assert_eq!(next_page(&mut parser).as_deref(), Some("second"));
    assert_eq!(next_page(&mut parser), None);
    assert_eq!(next_page(&mut parser), None);
}
