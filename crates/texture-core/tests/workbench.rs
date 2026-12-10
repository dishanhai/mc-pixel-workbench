use std::fs;

use serde_json::json;
use tempfile::{tempdir, TempDir};
use texture_core::{audit_snapshot, png_region, PixelEdit, Rect, Workspace};

const LAMP: &[u8] =
    include_bytes!("../../../fixtures/sample-pack/assets/workbench/textures/block/lumen_lamp.png");
const META: &[u8] = include_bytes!(
    "../../../fixtures/sample-pack/assets/workbench/textures/block/lumen_lamp.png.mcmeta"
);
const PANEL: &[u8] =
    include_bytes!("../../../fixtures/sample-pack/assets/workbench/textures/block/phase_panel.png");
const MATCH: &[u8] = include_bytes!(
    "../../../fixtures/sample-pack/assets/workbench/textures/block/phase_panel_match.png"
);
const GRID: &[u8] =
    include_bytes!("../../../fixtures/sample-pack/assets/workbench/textures/block/grid_probe.png");

fn place(dir: &TempDir, path: &str, bytes: &[u8]) {
    let dst = dir.path().join(path);
    fs::create_dir_all(dst.parent().unwrap()).unwrap();
    fs::write(dst, bytes).unwrap();
}

fn sample() -> (TempDir, Workspace) {
    let dir = tempdir().unwrap();
    place(&dir, "lamp.png", LAMP);
    place(&dir, "lamp.png.mcmeta", META);
    let ws = Workspace::new(dir.path()).unwrap();
    (dir, ws)
}

fn edit(x: u32, y: u32, rgba: [u8; 4]) -> PixelEdit {
    PixelEdit { x, y, rgba }
}

fn png(color: png::ColorType, depth: png::BitDepth, rgba: &[u8], indexed: bool) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, 2, 1);
    encoder.set_color(color);
    encoder.set_depth(depth);
    if indexed {
        encoder.set_palette(vec![4, 12, 78, 234, 21, 32]);
        encoder.set_trns(vec![0, 255]);
    }
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(rgba).unwrap();
    writer.finish().unwrap();
    bytes
}

#[test]
fn staged_edit_keeps_disk_unchanged_and_returns_a_straight_rgba_crop() {
    let (dir, mut ws) = sample();
    let source = ws.open("lamp.png").unwrap();
    assert_eq!((source.width, source.height, source.revision), (16, 48, 0));
    assert!(source.alpha_writable);
    let edits = [
        edit(0, 0, [171, 19, 22, 0]),
        edit(10, 10, [222, 45, 77, 255]),
    ];
    let staged = ws.preview("lamp.png", 0, &edits).unwrap();
    assert_eq!(staged.revision, 0);
    assert!(!staged.writable);
    assert_eq!(&staged.rgba[..4], [171, 19, 22, 0]);
    assert_eq!(ws.open("lamp.png").unwrap().rgba, source.rgba);
    let crop = png_region(
        &staged,
        Rect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        },
    )
    .unwrap();
    place(&dir, "crop.png", &crop);
    assert_eq!(ws.open("crop.png").unwrap().rgba, [171, 19, 22, 0]);

    let edited = ws.edit("lamp.png", 0, &edits).unwrap();
    assert!(edited.revision > source.revision);
    assert!(edited.can_undo && edited.dirty);
    assert_eq!(fs::read(dir.path().join("lamp.png")).unwrap(), LAMP);
    let diff = ws.diff("lamp.png").unwrap();
    assert_eq!((diff.changed_pixels, diff.visible_changed_pixels), (2, 1));
    assert_eq!(
        diff.bounds,
        Some(Rect {
            x: 0,
            y: 0,
            width: 11,
            height: 11
        })
    );

    let saved = ws.save("lamp.png", edited.revision).unwrap();
    assert!(!saved.dirty);
    assert_ne!(fs::read(dir.path().join("lamp.png")).unwrap(), LAMP);
    assert_eq!(fs::read(dir.path().join("lamp.png.mcmeta")).unwrap(), META);
    let reopened = ws.reload("lamp.png", saved.revision).unwrap();
    assert!(reopened.revision > saved.revision);
    assert_eq!(reopened.rgba, edited.rgba);
    assert!(!reopened.can_undo);
}

#[test]
fn stroke_is_atomic_deduplicated_and_reversible() {
    let (_dir, mut ws) = sample();
    let source = ws.open("lamp.png").unwrap();
    let error = ws
        .edit(
            "lamp.png",
            0,
            &[edit(0, 0, [1, 2, 3, 4]), edit(16, 0, [0; 4])],
        )
        .unwrap_err();
    assert_eq!(error.code(), "INVALID_EDIT");
    assert_eq!(ws.open("lamp.png").unwrap().rgba, source.rgba);

    let patch = [edit(1, 1, [4, 5, 6, 7]), edit(1, 1, [8, 9, 10, 11])];
    let edited = ws.edit("lamp.png", 0, &patch).unwrap();
    assert_eq!(&edited.rgba[68..72], [8, 9, 10, 11]);
    assert_eq!(ws.diff("lamp.png").unwrap().changed_pixels, 1);
    assert_eq!(
        ws.edit("lamp.png", 1, &patch).unwrap().revision,
        1,
        "no-op is not a stroke"
    );
    assert_eq!(ws.save("lamp.png", 0).unwrap_err().code(), "STALE_REVISION");
    assert_eq!(ws.undo("lamp.png", 0).unwrap_err().code(), "STALE_REVISION");

    let undo = ws.undo("lamp.png", 1).unwrap();
    assert_eq!(undo.revision, 2);
    assert_eq!(undo.rgba, source.rgba);
    assert!(!undo.dirty && undo.can_redo);
    let redo = ws.redo("lamp.png", 2).unwrap();
    assert_eq!(redo.revision, 3);
    assert_eq!(redo.rgba, edited.rgba);
    let undo = ws.undo("lamp.png", 3).unwrap();
    assert_eq!(undo.revision, 4);
    let branched = ws.edit("lamp.png", 4, &[edit(3, 3, [1, 2, 3, 7])]).unwrap();
    assert!(!branched.can_redo);
}

#[test]
fn detects_sidecar_rewrite_and_requires_explicit_reload() {
    let (dir, mut ws) = sample();
    ws.open("lamp.png").unwrap();
    ws.edit("lamp.png", 0, &[edit(1, 1, [42, 0, 0, 1])])
        .unwrap();
    let meta = br#"{"animation":{"frametime":12,"frames":[2,1]}}"#;
    place(&dir, "lamp.png.mcmeta", meta);
    assert_eq!(
        ws.save("lamp.png", 1).unwrap_err().code(),
        "EXTERNAL_CHANGE"
    );
    assert_eq!(
        ws.preview("lamp.png", 1, &[]).unwrap_err().code(),
        "EXTERNAL_CHANGE"
    );
    assert_eq!(fs::read(dir.path().join("lamp.png")).unwrap(), LAMP);
    assert_eq!(ws.open("lamp.png").unwrap_err().code(), "EXTERNAL_CHANGE");
    assert!(
        ws.cached_snapshot("lamp.png").unwrap().dirty,
        "unverified live draft stays cached for rescue, not served as current"
    );
    let after = ws.reload("lamp.png", 1).unwrap();
    assert_eq!(after.revision, 2);
    assert_eq!(after.animation.unwrap().frames[0].time, 12);
    assert!(!after.dirty);
    assert_eq!(
        ws.edit("lamp.png", 1, &[]).unwrap_err().code(),
        "STALE_REVISION"
    );
}

#[test]
fn refuses_external_png_rewrite_or_deletion() {
    let (dir, mut ws) = sample();
    ws.open("lamp.png").unwrap();
    ws.edit("lamp.png", 0, &[edit(0, 0, [42, 0, 0, 1])])
        .unwrap();
    place(&dir, "lamp.png", PANEL);
    assert_eq!(
        ws.save("lamp.png", 1).unwrap_err().code(),
        "EXTERNAL_CHANGE"
    );
    assert_eq!(fs::read(dir.path().join("lamp.png")).unwrap(), PANEL);
    fs::remove_file(dir.path().join("lamp.png")).unwrap();
    assert_eq!(
        ws.save("lamp.png", 1).unwrap_err().code(),
        "EXTERNAL_CHANGE"
    );
    assert!(!dir.path().join("lamp.png").exists());
}

#[test]
fn locks_canonical_root_and_releases_on_drop() {
    let dir = tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    assert_eq!(
        Workspace::new(dir.path().join(".")).unwrap_err().code(),
        "WORKSPACE_BUSY"
    );
    drop(ws);
    assert!(Workspace::new(dir.path()).is_ok());
}

#[test]
fn overlapping_workspaces_detect_prior_save() {
    let dir = tempdir().unwrap();
    place(&dir, "nested/panel.png", PANEL);
    let mut parent = Workspace::new(dir.path()).unwrap();
    let mut child = Workspace::new(dir.path().join("nested")).unwrap();
    parent.open("nested/panel.png").unwrap();
    child.open("panel.png").unwrap();
    child
        .edit("panel.png", 0, &[edit(1, 1, [1, 2, 3, 4])])
        .unwrap();
    child.save("panel.png", 1).unwrap();
    assert_eq!(
        parent
            .edit("nested/panel.png", 0, &[edit(2, 2, [8, 7, 6, 5])])
            .unwrap_err()
            .code(),
        "EXTERNAL_CHANGE"
    );
}

#[test]
fn rgb_save_preserves_color_type_and_metadata_round_trip() {
    let dir = tempdir().unwrap();
    place(
        &dir,
        "rgb.png",
        &png(
            png::ColorType::Rgb,
            png::BitDepth::Eight,
            &[1, 2, 3, 4, 5, 6],
            false,
        ),
    );
    place(&dir, "panel.png", PANEL);
    let mut ws = Workspace::new(dir.path()).unwrap();
    let rgb = ws.open("rgb.png").unwrap();
    assert!(rgb.writable);
    assert!(!rgb.alpha_writable);
    assert_eq!(
        ws.edit("rgb.png", 0, &[edit(1, 0, [1, 2, 3, 4])])
            .unwrap_err()
            .code(),
        "INVALID_EDIT"
    );
    ws.edit("rgb.png", 0, &[edit(1, 0, [5, 6, 7, 255])])
        .unwrap();
    ws.save("rgb.png", 1).unwrap();
    assert_eq!(
        fs::read(dir.path().join("rgb.png")).unwrap()[25],
        2,
        "PNG truecolor remains RGB"
    );
    let raw_chunk = |bytes: &[u8]| {
        let kind = bytes.windows(4).position(|b| b == b"pHYs").unwrap();
        bytes[kind - 4..kind + 17].to_vec()
    };
    let panel = ws.open("panel.png").unwrap();
    let panel = ws
        .edit(
            "panel.png",
            panel.revision,
            &[edit(4, 4, [98, 22, 11, 195])],
        )
        .unwrap();
    ws.save("panel.png", panel.revision).unwrap();
    assert_eq!(
        raw_chunk(&fs::read(dir.path().join("panel.png")).unwrap()),
        raw_chunk(PANEL)
    );
}

#[test]
fn indexed_and_16bit_previews_are_read_only() {
    let dir = tempdir().unwrap();
    let palette = png(png::ColorType::Indexed, png::BitDepth::Eight, &[0, 1], true);
    let deep = png(
        png::ColorType::Rgba,
        png::BitDepth::Sixteen,
        &[
            0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xff, 0xff, 0, 0, 0, 0, 0, 0, 0, 1,
        ],
        false,
    );
    place(&dir, "palette.png", &palette);
    place(&dir, "deep.png", &deep);
    let mut ws = Workspace::new(dir.path()).unwrap();
    let a = ws.open("palette.png").unwrap();
    let b = ws.open("deep.png").unwrap();
    assert_eq!(a.rgba, [4, 12, 78, 0, 234, 21, 32, 255]);
    assert_eq!(&b.rgba[..4], [0x12, 0x56, 0x9a, 0xff]);
    assert!(a.read_only_reason.is_some() && b.read_only_reason.is_some());
    assert_eq!(
        ws.edit("palette.png", 0, &[edit(0, 0, [1, 2, 3, 4])])
            .unwrap_err()
            .code(),
        "READ_ONLY"
    );
    assert_eq!(
        ws.edit("deep.png", b.revision, &[edit(0, 0, [1, 2, 3, 4])])
            .unwrap_err()
            .code(),
        "READ_ONLY"
    );
    assert_eq!(fs::read(dir.path().join("palette.png")).unwrap(), palette);
    assert_eq!(fs::read(dir.path().join("deep.png")).unwrap(), deep);
}

#[test]
fn resolves_frame_order_ticks_and_defaults_without_rewriting_metadata() {
    let (dir, mut ws) = sample();
    let animation = ws.open("lamp.png").unwrap().animation.unwrap();
    assert_eq!((animation.frame_width, animation.frame_height), (16, 16));
    assert_eq!(
        animation
            .frames
            .iter()
            .map(|f| (f.index, f.time))
            .collect::<Vec<_>>(),
        [(0, 2), (2, 3), (1, 2)]
    );
    assert!(!animation.interpolate);
    place(&dir, "lamp.png.mcmeta", br#"{"animation":{"width":8,"height":16,"frametime":2,"interpolate":true,"frames":[2,{"index":2,"time":3},5]}}"#);
    let small = ws.reload("lamp.png", 0).unwrap().animation.unwrap();
    assert_eq!((small.frame_width, small.frame_height), (8, 16));
    assert_eq!(
        small
            .frames
            .iter()
            .map(|f| (f.index, f.time))
            .collect::<Vec<_>>(),
        [(2, 2), (2, 3), (5, 2)]
    );
    assert!(small.interpolate);
    place(
        &dir,
        "lamp.png.mcmeta",
        br#"{"animation":{"height":12,"frames":[]}}"#,
    );
    let defaults = ws.reload("lamp.png", 1).unwrap().animation.unwrap();
    assert_eq!(
        (
            defaults.frame_width,
            defaults.frame_height,
            defaults.frames.len()
        ),
        (16, 12, 4)
    );
}

#[test]
fn a_bad_frame_is_diagnosed_not_guessed() {
    let (dir, mut ws) = sample();
    place(&dir, "lamp.png.mcmeta", br#"{"animation":{"frames":[9]}}"#);
    let actual = ws.open("lamp.png").unwrap();
    assert!(actual.animation.is_none());
    assert!(actual.animation_error.unwrap().contains("source frame 9"));
    let findings = ws.audit(Some("lamp.png")).unwrap();
    let problem = findings
        .iter()
        .find(|f| f.rule_id == "animation.invalid")
        .unwrap();
    assert_eq!(problem.certainty, "confirmed");
    assert_eq!(problem.assets[0].revision, Some(0));
    assert_eq!(problem.assets[0].roi.unwrap().height, 48);
}

#[test]
fn audit_reports_visible_duplicates_but_not_same_bytes_or_playback() {
    let dir = tempdir().unwrap();
    place(&dir, "first.png", PANEL);
    place(&dir, "second.png", MATCH);
    place(
        &dir,
        "second.png.mcmeta",
        br#"{"animation":{"frametime":2}}"#,
    );
    place(&dir, "third.png", PANEL);
    let mut ws = Workspace::new(dir.path()).unwrap();
    let findings = ws.audit(None).unwrap();
    let visible = findings
        .iter()
        .find(|f| f.rule_id == "duplicate.visible_texels")
        .unwrap();
    assert_eq!(visible.assets[0].asset_id, "first.png");
    assert_eq!(visible.assets[1].asset_id, "second.png");
    assert_eq!(visible.assets[0].revision, None);
    assert_eq!(visible.evidence["samePngBytes"], json!(false));
    assert_eq!(visible.evidence["sameRGBA"], json!(false));
    assert_eq!(visible.evidence["sameKnownAnimationTiming"], json!(false));
    assert!(findings.iter().any(|f| f.rule_id == "duplicate.png_bytes"));
    assert_eq!(
        fs::read(dir.path().join("second.png")).unwrap(),
        MATCH,
        "read-only reports"
    );
}

#[test]
fn audit_points_to_texel_and_skips_intentionally_translucent_source() {
    let dir = tempdir().unwrap();
    place(&dir, "grid.png", GRID);
    let mut ws = Workspace::new(dir.path()).unwrap();
    let mut sheet = ws.open("grid.png").unwrap();
    let findings = audit_snapshot(&sheet);
    let mix = findings
        .iter()
        .find(|f| f.rule_id == "grid.suspect_mixed_2x")
        .unwrap();
    assert_eq!(mix.certainty, "heuristic");
    assert_eq!(
        mix.assets[0].roi,
        Some(Rect {
            x: 2,
            y: 4,
            width: 2,
            height: 2
        })
    );
    sheet.rgba[3] = 42;
    assert!(!audit_snapshot(&sheet)
        .iter()
        .any(|f| f.rule_id == "grid.suspect_mixed_2x"));
}

#[test]
fn rejects_escaping_paths_and_invalid_regions() {
    let (dir, mut ws) = sample();
    for name in [
        "../lamp.png",
        "/lamp.png",
        "C:/lamp.png",
        "dir//lamp.png",
        "dir/../lamp.png",
        "dir\\lamp.png",
        "./lamp.png",
    ] {
        assert_eq!(ws.open(name).unwrap_err().code(), "INVALID_ASSET", "{name}");
    }
    assert_eq!(ws.list_assets().unwrap().len(), 1);
    assert!(!dir.path().join("lamp.PNG.mcmeta").is_dir());
    let snapshot = ws.open("lamp.png").unwrap();
    assert!(png_region(
        &snapshot,
        Rect {
            x: 0,
            y: 47,
            width: 1,
            height: 2
        }
    )
    .is_err());
}

#[test]
fn invalid_png_does_not_bypass_the_workbench_decoder() {
    let (dir, mut ws) = sample();
    place(&dir, "truncated.png", &LAMP[..LAMP.len() - 3]);
    let mut corrupted = LAMP.to_vec();
    *corrupted.last_mut().unwrap() ^= 1;
    place(&dir, "bad_crc.png", &corrupted);
    assert_eq!(ws.open("truncated.png").unwrap_err().code(), "INVALID_PNG");
    assert_eq!(ws.open("bad_crc.png").unwrap_err().code(), "INVALID_PNG");
}

#[test]
fn read_only_visits_can_continue_past_the_cache_capacity() {
    let dir = tempdir().unwrap();
    place(&dir, "reference.png", PANEL);
    let mut workspace = Workspace::new(dir.path()).unwrap();
    assert_eq!(workspace.cached_revision("reference.png"), None);
    let original = workspace.open("reference.png").unwrap();
    assert_eq!(
        workspace.cached_revision("reference.png"),
        Some(original.revision)
    );
    let mut last_revision = original.revision;
    for index in 0..40 {
        let asset = format!("panel-{index}.png");
        place(&dir, &asset, PANEL);
        let snapshot = workspace.open(&asset).unwrap();
        assert!(snapshot.revision > last_revision);
        assert!(!snapshot.dirty);
        last_revision = snapshot.revision;
    }
    assert_eq!(workspace.cached_revision("reference.png"), None);
    assert_eq!(
        workspace.cached_revision("panel-39.png"),
        Some(last_revision)
    );
    let revisited = workspace.open("reference.png").unwrap();
    assert!(revisited.revision > last_revision);
    assert_eq!(
        workspace.cached_revision("reference.png"),
        Some(revisited.revision)
    );
    assert_eq!(revisited.rgba, original.rgba);
    assert_eq!(fs::read(dir.path().join("reference.png")).unwrap(), PANEL);
}

#[test]
fn evicted_proposal_does_not_apply_or_save_over_an_external_change() {
    let (dir, mut workspace) = sample();
    let original = workspace.open("lamp.png").unwrap();
    let patch = [edit(0, 0, [250, 40, 9, 255])];
    assert!(
        workspace
            .preview("lamp.png", original.revision, &patch)
            .unwrap()
            .dirty
    );
    for index in 0..40 {
        let asset = format!("panel-{index}.png");
        place(&dir, &asset, PANEL);
        workspace.open(&asset).unwrap();
    }
    place(&dir, "lamp.png", MATCH);
    let replacement_meta = br#"{"animation":{"frametime":12},"annotation":"external"}"#;
    place(&dir, "lamp.png.mcmeta", replacement_meta);
    assert_eq!(
        workspace
            .edit("lamp.png", original.revision, &patch)
            .unwrap_err()
            .code(),
        "STALE_REVISION"
    );
    assert_eq!(
        workspace
            .save("lamp.png", original.revision)
            .unwrap_err()
            .code(),
        "STALE_REVISION"
    );
    assert_eq!(fs::read(dir.path().join("lamp.png")).unwrap(), MATCH);
    assert_eq!(
        fs::read(dir.path().join("lamp.png.mcmeta")).unwrap(),
        replacement_meta
    );

    let current = workspace.open("lamp.png").unwrap();
    assert!(current.revision > original.revision);
    assert_eq!(current.animation.unwrap().frames[0].time, 12);
    let current = workspace
        .edit("lamp.png", current.revision, &patch)
        .unwrap();
    workspace.save("lamp.png", current.revision).unwrap();
    assert_ne!(fs::read(dir.path().join("lamp.png")).unwrap(), MATCH);
    assert_eq!(
        fs::read(dir.path().join("lamp.png.mcmeta")).unwrap(),
        replacement_meta
    );
}

#[test]
fn cache_preserves_dirty_drafts_even_when_clean_documents_are_evicted() {
    let (dir, mut workspace) = sample();
    let original = workspace.open("lamp.png").unwrap();
    let draft = workspace
        .edit(
            "lamp.png",
            original.revision,
            &[edit(4, 5, [18, 19, 20, 21])],
        )
        .unwrap();
    for index in 0..40 {
        let asset = format!("panel-{index}.png");
        place(&dir, &asset, PANEL);
        workspace.open(&asset).unwrap();
    }
    let retained = workspace.open("lamp.png").unwrap();
    assert_eq!(retained.revision, draft.revision);
    assert_eq!(retained.rgba, draft.rgba);
    assert!(retained.dirty && retained.can_undo);
    let restored = workspace.undo("lamp.png", retained.revision).unwrap();
    assert_eq!(restored.rgba, original.rgba);
    assert!(!restored.dirty);
    assert_eq!(fs::read(dir.path().join("lamp.png")).unwrap(), LAMP);
}

#[test]
fn all_dirty_cache_requires_explicit_save_or_undo_before_loading_another_asset() {
    let dir = tempdir().unwrap();
    let mut workspace = Workspace::new(dir.path()).unwrap();
    let mut revisions = Vec::new();
    for index in 0..32 {
        let asset = format!("panel-{index}.png");
        place(&dir, &asset, PANEL);
        let snapshot = workspace.open(&asset).unwrap();
        let dirty = workspace
            .edit(&asset, snapshot.revision, &[edit(1, 1, [19, 18, 17, 16])])
            .unwrap();
        assert!(dirty.dirty);
        revisions.push(dirty.revision);
    }
    place(&dir, "next.png", PANEL);
    assert_eq!(
        workspace.open("next.png").unwrap_err().code(),
        "LIMIT_EXCEEDED"
    );
    assert_eq!(
        workspace.open("panel-1.png").unwrap().revision,
        revisions[1]
    );
    assert_eq!(fs::read(dir.path().join("panel-0.png")).unwrap(), PANEL);
    workspace.save("panel-0.png", revisions[0]).unwrap();
    assert!(workspace.open("next.png").is_ok());
    assert!(workspace.open("panel-1.png").unwrap().dirty);
    assert_ne!(fs::read(dir.path().join("panel-0.png")).unwrap(), PANEL);
}

#[test]
fn cached_reopen_refreshes_read_only_png_and_sidecar_as_new_revisions() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("probe.png");
    let mut original = Vec::new();
    let mut encoder = png::Encoder::new(&mut original, 2, 4);
    encoder.set_color(png::ColorType::Rgba);
    encoder
        .add_itxt_chunk("Description".into(), "Read only".into())
        .unwrap();
    encoder
        .write_header()
        .unwrap()
        .write_image_data(&[1, 2, 3, 255].repeat(8))
        .unwrap();
    fs::write(&path, &original).unwrap();
    place(
        &dir,
        "probe.png.mcmeta",
        br#"{"animation":{"frametime":4}}"#,
    );
    let mut ws = Workspace::new(dir.path()).unwrap();
    let first = ws.open("probe.png").unwrap();
    assert_eq!((first.width, first.height, first.writable), (2, 4, false));
    assert_eq!(first.animation.unwrap().frames[0].time, 4);
    place(
        &dir,
        "probe.png.mcmeta",
        br#"{"animation":{"frametime":8}}"#,
    );
    assert_eq!(
        ws.verified_snapshot("probe.png").unwrap_err().code(),
        "EXTERNAL_CHANGE"
    );
    let second = ws.open("probe.png").unwrap();
    assert!(second.revision > first.revision);
    assert_eq!(second.animation.unwrap().frames[0].time, 8);
    assert_eq!(fs::read(&path).unwrap(), original);

    let replacement = dir.path().join("replacement.png");
    texture_core::publish_new_png(&replacement, 1, 1, &[200, 20, 30, 255]).unwrap();
    let new_bytes = fs::read(replacement).unwrap();
    fs::write(&path, &new_bytes).unwrap();
    let third = ws.open("probe.png").unwrap();
    assert!(third.revision > second.revision);
    assert_eq!((third.width, third.height, third.dirty), (1, 1, false));
    assert_eq!(third.rgba, [200, 20, 30, 255]);
    assert_eq!(
        ws.preview("probe.png", first.revision, &[])
            .unwrap_err()
            .code(),
        "STALE_REVISION"
    );
    assert_eq!(fs::read(&path).unwrap(), new_bytes);
}

#[test]
fn editor_reselects_other_dirty_asset_after_external_deletion_or_replacement() {
    for delete in [true, false] {
        let (root, mut ws) = sample();
        let a = ws.open("lamp.png").unwrap();
        // One iteration has a pixel draft; the other has only a metadata draft.
        let expected = if delete {
            ws.edit("lamp.png", a.revision, &[edit(0, 0, [4, 3, 2, 1])])
                .unwrap()
        } else {
            ws.edit_timeline(
                "lamp.png",
                a.revision,
                texture_core::TimelineAction::Time {
                    step: 0,
                    ticks: Some(91),
                },
            )
            .unwrap()
        };
        place(&root, "panel.png", PANEL);
        let (b, conflict) = ws.open_for_editor("panel.png").unwrap();
        assert!(!conflict);
        let a_path = root.path().join("lamp.png");
        if delete {
            fs::remove_file(&a_path).unwrap();
            assert!(!ws
                .list_assets()
                .unwrap()
                .iter()
                .any(|a| a.asset_id == "lamp.png"));
            assert!(ws
                .editor_assets()
                .unwrap()
                .iter()
                .any(|a| a.asset_id == "lamp.png"));
        } else {
            fs::write(
                root.path().join("lamp.png.mcmeta"),
                br#"{"animation":{"frametime":57}}"#,
            )
            .unwrap();
        }
        assert_eq!(ws.open("lamp.png").unwrap_err().code(), "EXTERNAL_CHANGE");
        let (reopened, conflict) = ws.open_for_editor("lamp.png").unwrap();
        assert!(conflict);
        assert_eq!(reopened.revision, expected.revision);
        assert_eq!(reopened.rgba, expected.rgba);
        assert_eq!(reopened.animation, expected.animation);
        assert_eq!(reopened.dirty, delete);
        assert_eq!(reopened.timeline.unwrap().dirty, !delete);
        assert_eq!(ws.open("panel.png").unwrap().revision, b.revision);
        let target = root.path().join("recovered.png");
        assert!(ws
            .rescue_texture("lamp.png", reopened.revision, &target)
            .unwrap());
        assert!(target.exists());
        if delete {
            assert!(!a_path.exists());
        } else {
            assert_eq!(
                fs::read(root.path().join("lamp.png.mcmeta")).unwrap(),
                br#"{"animation":{"frametime":57}}"#
            );
        }
    }
}
