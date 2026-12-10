use serde_json::{json, Value};
use std::{fs, path::Path};
use texture_core::{Error, PixelEdit, TimelineAction as Edit, Workspace};

fn png(path: &Path, width: u32, height: u32, color: png::ColorType) -> Vec<u8> {
    let channels = if color == png::ColorType::Rgba { 4 } else { 3 };
    let values: Vec<u8> = (0..width * height * channels).map(|n| n as u8).collect();
    let mut bytes = Vec::new();
    let mut enc = png::Encoder::new(&mut bytes, width, height);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_color(color);
    let mut writer = enc.write_header().unwrap();
    writer.write_image_data(&values).unwrap();
    writer.finish().unwrap();
    fs::write(path, &bytes).unwrap();
    bytes
}

fn fixture(metadata: &str) -> (tempfile::TempDir, Vec<u8>, Workspace) {
    let root = tempfile::tempdir().unwrap();
    let original = png(&root.path().join("probe.png"), 2, 6, png::ColorType::Rgba);
    fs::write(root.path().join("probe.png.mcmeta"), metadata).unwrap();
    let workspace = Workspace::new(root.path()).unwrap();
    (root, original, workspace)
}

fn sequence(doc: &texture_core::Snapshot) -> Vec<(u32, u32)> {
    doc.animation
        .as_ref()
        .unwrap()
        .frames
        .iter()
        .map(|f| (f.index, f.time))
        .collect()
}

#[test]
fn repeated_steps_own_duration_but_share_the_source_and_preserve_unknown_fields() {
    let meta = r#"{"extra":{"keep":true},"animation":{"frametime":2,"frames":[0,1,{"index":0,"time":5,"note":"keep"}],"other":99,"interpolate":true}}"#;
    let (dir, image, mut ws) = fixture(meta);
    let id = "probe.png";
    let doc = ws.open(id).unwrap();
    let first_keys = doc.timeline.as_ref().unwrap().step_keys.clone();
    let doc = ws
        .edit_timeline(
            id,
            doc.revision,
            Edit::Time {
                step: 2,
                ticks: Some(9),
            },
        )
        .unwrap();
    assert_eq!(sequence(&doc), [(0, 2), (1, 2), (0, 9)]);
    let doc = ws
        .edit_timeline(id, doc.revision, Edit::Move { step: 2, to: 1 })
        .unwrap();
    assert_eq!(
        doc.timeline.as_ref().unwrap().step_keys,
        [first_keys[0], first_keys[2], first_keys[1]]
    );
    let doc = ws
        .edit_timeline(id, doc.revision, Edit::Duplicate { step: 1 })
        .unwrap();
    let doc = ws
        .edit_timeline(
            id,
            doc.revision,
            Edit::Time {
                step: 2,
                ticks: None,
            },
        )
        .unwrap();
    let doc = ws
        .edit_timeline(id, doc.revision, Edit::Insert { at: 4, source: 2 })
        .unwrap();
    assert_eq!(sequence(&doc), [(0, 2), (0, 9), (0, 2), (1, 2), (2, 2)]);
    assert!(doc.timeline.as_ref().unwrap().dirty);
    assert!(!doc.dirty);
    assert!(matches!(
        ws.edit_timeline(
            id,
            doc.revision,
            Edit::Time {
                step: 1,
                ticks: Some(0)
            }
        ),
        Err(Error::InvalidEdit(_))
    ));
    assert!(matches!(
        ws.edit_timeline(id, doc.revision, Edit::Insert { at: 0, source: 3 }),
        Err(Error::InvalidEdit(_))
    ));
    assert_eq!(
        fs::read(dir.path().join("probe.png.mcmeta")).unwrap(),
        meta.as_bytes()
    );
    let saved = ws.save_timeline(id, doc.revision).unwrap();
    assert!(!saved.timeline.as_ref().unwrap().dirty);
    let raw: Value =
        serde_json::from_slice(&fs::read(dir.path().join("probe.png.mcmeta")).unwrap()).unwrap();
    assert_eq!(raw["extra"], json!({"keep":true}));
    assert_eq!(
        raw["animation"]["frames"][1],
        json!({"index":0,"time":9,"note":"keep"})
    );
    assert_eq!(
        raw["animation"]["frames"][2],
        json!({"index":0,"note":"keep"})
    );
    assert_eq!(raw["animation"]["other"], 99);
    assert_eq!(raw["animation"]["interpolate"], true);
    assert_eq!(fs::read(dir.path().join(id)).unwrap(), image);
    drop(ws);
    let reopened = Workspace::new(dir.path()).unwrap().open(id).unwrap();
    assert_eq!(sequence(&reopened), sequence(&saved));
}

#[test]
fn sidecar_and_pixel_saves_never_clear_or_write_the_other_draft() {
    let meta = r#"{ "animation": { "frametime": 2 } }"#;
    let (dir, original, mut ws) = fixture(meta);
    let id = "probe.png";
    let doc = ws.open(id).unwrap();
    ws.save_timeline(id, doc.revision).unwrap();
    assert_eq!(
        fs::read(dir.path().join("probe.png.mcmeta")).unwrap(),
        meta.as_bytes()
    );
    let doc = ws
        .edit(
            id,
            doc.revision,
            &[PixelEdit {
                x: 0,
                y: 0,
                rgba: [10, 20, 30, 128],
            }],
        )
        .unwrap();
    let doc = ws
        .edit_timeline(
            id,
            doc.revision,
            Edit::Time {
                step: 0,
                ticks: Some(7),
            },
        )
        .unwrap();
    let doc = ws.save_timeline(id, doc.revision).unwrap();
    assert!(doc.dirty && doc.can_undo);
    assert_eq!(fs::read(dir.path().join(id)).unwrap(), original);
    let saved_meta = fs::read(dir.path().join("probe.png.mcmeta")).unwrap();
    let doc = ws
        .edit_timeline(
            id,
            doc.revision,
            Edit::Time {
                step: 1,
                ticks: Some(8),
            },
        )
        .unwrap();
    let doc = ws.save(id, doc.revision).unwrap();
    assert!(!doc.dirty);
    assert!(doc.timeline.as_ref().unwrap().dirty);
    assert_eq!(
        fs::read(dir.path().join("probe.png.mcmeta")).unwrap(),
        saved_meta
    );
    let reset = ws.edit_timeline(id, doc.revision, Edit::Reset).unwrap();
    assert_eq!(sequence(&reset), [(0, 7), (1, 2), (2, 2)]);
    assert!(!reset.timeline.unwrap().dirty);
}

#[test]
fn saving_or_exporting_timing_keeps_unknown_high_precision_numbers() {
    let integer = "18446744073709551617";
    let fractional = "1.123456789012345678901234567890";
    let metadata = format!(
        r#"{{"animation":{{"frames":[0,1,2]}},"plugin":{{"units":{integer},"ratio":{fractional}}}}}"#,
    );
    let (dir, original, mut ws) = fixture(&metadata);
    let id = "probe.png";
    let before = ws.open(id).unwrap();
    let draft = ws
        .edit_timeline(
            id,
            before.revision,
            Edit::Time {
                step: 0,
                ticks: Some(3),
            },
        )
        .unwrap();
    let copy = dir.path().join("copy.png");
    ws.export_texture(id, draft.revision, &copy, None).unwrap();
    assert_eq!(fs::read(&copy).unwrap(), original);
    let candidate = fs::read_to_string(dir.path().join("copy.png.mcmeta")).unwrap();
    assert_eq!(
        fs::read_to_string(dir.path().join("probe.png.mcmeta")).unwrap(),
        metadata
    );
    ws.save_timeline(id, draft.revision).unwrap();
    let saved = fs::read_to_string(dir.path().join("probe.png.mcmeta")).unwrap();
    assert_eq!(candidate, saved);
    for value in [integer, fractional] {
        assert!(saved.contains(value), "unknown field changed: {saved}");
    }
}

#[test]
fn timing_only_draft_stays_cached_and_external_changes_do_not_write() {
    let (dir, original, mut ws) = fixture(r#"{"animation":{"frames":[0]}}"#);
    let id = "probe.png";
    let doc = ws.open(id).unwrap();
    assert!(ws
        .edit_timeline(id, doc.revision, Edit::Remove { step: 0 })
        .is_err());
    let doc = ws
        .edit_timeline(
            id,
            doc.revision,
            Edit::Time {
                step: 0,
                ticks: Some(4),
            },
        )
        .unwrap();
    for i in 0..40 {
        let name = format!("other_{i}.png");
        fs::write(dir.path().join(&name), &original).unwrap();
        ws.open(&name).unwrap();
    }
    assert_eq!(ws.open(id).unwrap().revision, doc.revision);
    assert!(ws.open(id).unwrap().timeline.unwrap().dirty);
    let sidecar = dir.path().join("probe.png.mcmeta");
    fs::write(&sidecar, r#"{"animation":{"frames":[2]}}"#).unwrap();
    assert!(matches!(
        ws.save_timeline(id, doc.revision),
        Err(Error::ExternalChange)
    ));
    assert_eq!(ws.open(id).unwrap_err().code(), "EXTERNAL_CHANGE");
    assert!(
        ws.cached_snapshot(id)
            .unwrap()
            .timeline
            .as_ref()
            .unwrap()
            .dirty
    );
    assert_eq!(
        fs::read_to_string(&sidecar).unwrap(),
        r#"{"animation":{"frames":[2]}}"#
    );
    assert_eq!(fs::read(dir.path().join(id)).unwrap(), original);
}

#[test]
fn append_materializes_implicit_playback_and_only_paints_the_new_tile() {
    let meta = r#"{"animation":{"frametime":2},"keep":[1,2]}"#;
    let (dir, original, mut ws) = fixture(meta);
    let id = "probe.png";
    let doc = ws.open(id).unwrap();
    let draft = ws.preview_append_frame(id, doc.revision, 1).unwrap();
    assert_eq!((draft.width, draft.height), (2, 8));
    assert_eq!(&draft.rgba[..48], doc.rgba.as_slice());
    assert_eq!(&draft.rgba[48..], &[0; 16]);
    assert_eq!(sequence(&draft), [(0, 2), (3, 2), (1, 2), (2, 2)]);
    let forbidden = PixelEdit {
        x: 0,
        y: 5,
        rgba: [9, 8, 7, 128],
    };
    assert!(ws
        .save_appended_copy(id, doc.revision, 1, "copy.png", &[forbidden])
        .is_err());
    assert!(!dir.path().join("copy.png.mcmeta").exists());
    let dot = PixelEdit { y: 7, ..forbidden };
    let new = ws
        .save_appended_copy(id, doc.revision, 1, "copy.png", &[dot])
        .unwrap();
    let saved = ws.open(&new.asset_id).unwrap();
    assert_eq!(sequence(&saved), sequence(&draft));
    assert_eq!(&saved.rgba[..48], doc.rgba.as_slice());
    assert_eq!(&saved.rgba[56..60], &[9, 8, 7, 128]);
    let value: Value =
        serde_json::from_slice(&fs::read(dir.path().join("copy.png.mcmeta")).unwrap()).unwrap();
    assert_eq!(value["animation"]["frames"], json!([0, 3, 1, 2]));
    assert_eq!(value["keep"], json!([1, 2]));
    assert_eq!(fs::read(dir.path().join(id)).unwrap(), original);
    assert_eq!(
        fs::read_to_string(dir.path().join("probe.png.mcmeta")).unwrap(),
        meta
    );
}

#[test]
fn append_pins_width_only_geometry_and_never_overwrites_either_file() {
    let (dir, original, mut ws) = fixture(r#"{"animation":{"width":2,"frames":[]}}"#);
    let id = "probe.png";
    let doc = ws.open(id).unwrap();
    let draft = ws.preview_append_frame(id, doc.revision, 1).unwrap();
    assert_eq!((draft.width, draft.height), (2, 12));
    assert_eq!(draft.animation.unwrap().frame_height, 6);
    let png = dir.path().join("target.png");
    let meta = dir.path().join("target.png.mcmeta");
    fs::write(&png, b"existing PNG").unwrap();
    assert!(ws
        .save_appended_copy(id, doc.revision, 1, "target.png", &[])
        .is_err());
    assert!(!meta.exists());
    assert_eq!(fs::read(&png).unwrap(), b"existing PNG");
    fs::remove_file(&png).unwrap();
    fs::write(&meta, b"existing sidecar").unwrap();
    assert!(ws
        .save_appended_copy(id, doc.revision, 1, "target.png", &[])
        .is_err());
    assert!(!png.exists());
    assert_eq!(fs::read(&meta).unwrap(), b"existing sidecar");
    assert!(ws
        .save_appended_copy(id, doc.revision, 1, "../escape.png", &[])
        .is_err());
    assert_eq!(fs::read(dir.path().join(id)).unwrap(), original);
}

#[test]
fn multi_column_and_rgb_can_edit_timing_but_cannot_append() {
    let (dir, _, mut ws) = fixture(r#"{"animation":{"width":1,"height":2}}"#);
    let doc = ws.open("probe.png").unwrap();
    assert!(!doc.timeline.unwrap().can_append);
    assert!(ws
        .preview_append_frame("probe.png", doc.revision, 1)
        .is_err());
    png(&dir.path().join("rgb.png"), 2, 4, png::ColorType::Rgb);
    fs::write(dir.path().join("rgb.png.mcmeta"), r#"{"animation":{}}"#).unwrap();
    let doc = ws.open("rgb.png").unwrap();
    assert!(!doc.timeline.unwrap().can_append);
    let updated = ws
        .edit_timeline(
            "rgb.png",
            doc.revision,
            Edit::Time {
                step: 0,
                ticks: Some(4),
            },
        )
        .unwrap();
    assert_eq!(sequence(&updated), [(0, 4), (1, 1)]);
}
