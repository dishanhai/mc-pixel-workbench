use std::{fs, path::Path, sync::Barrier, thread};

use serde_json::json;
use tempfile::tempdir;
use texture_core::{
    summarize_palette, PaletteAction, PaletteScope, PaletteStore, PixelEdit, Snapshot, Workspace,
    MAX_PALETTE_COLORS,
};

const PNG: &[u8] = include_bytes!(
    "../../../fixtures/sample-pack/assets/workbench/textures/block/palette_probe.png"
);
const META: &[u8] = include_bytes!(
    "../../../fixtures/sample-pack/assets/workbench/textures/block/palette_probe.png.mcmeta"
);
const ASSET: &str = "probe.png";

fn install(root: &Path, meta: &[u8]) -> Workspace {
    fs::write(root.join(ASSET), PNG).unwrap();
    fs::write(root.join("probe.png.mcmeta"), meta).unwrap();
    Workspace::new(root).unwrap()
}

fn frame(frame_index: u32) -> PaletteScope {
    PaletteScope::Frame { frame_index }
}

fn add(group_id: Option<String>, rgba: &str) -> PaletteAction {
    PaletteAction::AddSwatch {
        group_id,
        name: None,
        rgba: rgba.into(),
    }
}

fn apply(store: &mut PaletteStore, action: PaletteAction) -> texture_core::PaletteCommit {
    let rev = store.snapshot().revision.clone();
    store.apply(&rev, action).unwrap()
}

#[test]
fn counts_raw_source_texels_not_playback_steps_or_hidden_rgb() {
    let temp = tempdir().unwrap();
    let mut ws = install(temp.path(), META);
    let src = ws.open(ASSET).unwrap();
    let sequence = &src.animation.as_ref().unwrap().frames;
    assert_eq!(
        sequence.iter().map(|f| f.index).collect::<Vec<_>>(),
        [0, 1, 0]
    );
    assert_eq!(sequence[1].time, 3);

    let current = summarize_palette(&src, frame(0)).unwrap();
    assert_eq!(
        serde_json::to_value(&current).unwrap(),
        json!({
            "scope":{"kind":"frame","frameIndex":0},
            "totalPixels":4,"transparentPixels":1,"distinctVisibleColors":2,
            "colors":[{"rgba":"#102030FF","count":2},{"rgba":"#10203080","count":1}]
        }),
    );
    let whole = summarize_palette(&src, PaletteScope::SourceSheet).unwrap();
    assert_eq!(
        serde_json::to_value(&whole).unwrap(),
        json!({
            "scope":{"kind":"source_sheet"},
            "totalPixels":12,"transparentPixels":2,"distinctVisibleColors":4,
            "colors":[
                {"rgba":"#00FF00FF","count":3},{"rgba":"#102030FF","count":3},
                {"rgba":"#0000FFFF","count":2},{"rgba":"#10203080","count":2}
            ]
        }),
    );
    let unplayed = summarize_palette(&src, frame(2)).unwrap();
    assert_eq!(unplayed.colors[0].rgba, "#00FF00FF");
    assert_eq!(unplayed.colors[0].count, 3);
    assert_eq!(
        summarize_palette(&src, frame(3)).unwrap_err().code(),
        "INVALID_EDIT"
    );
    assert_eq!(&src.rgba[8..12], &[0x12, 0x34, 0x56, 0]);
    assert_eq!(fs::read(temp.path().join(ASSET)).unwrap(), PNG);
    assert_eq!(
        fs::read(temp.path().join("probe.png.mcmeta")).unwrap(),
        META
    );
}

#[test]
fn counts_unsaved_undo_and_redo_without_touching_the_assets() {
    let temp = tempdir().unwrap();
    let mut ws = install(temp.path(), META);
    let initial = ws.open(ASSET).unwrap();
    let changed = ws
        .edit(
            ASSET,
            initial.revision,
            &[PixelEdit {
                x: 0,
                y: 1,
                rgba: [0x10, 0x20, 0x30, 0x80],
            }],
        )
        .unwrap();
    let live = ws.cached_snapshot(ASSET).unwrap();
    assert_eq!(live.revision, changed.revision);
    let stats = summarize_palette(live, frame(0)).unwrap();
    assert_eq!(stats.transparent_pixels, 0);
    assert_eq!(stats.colors[0].rgba, "#10203080");
    assert_eq!(stats.colors[0].count, 2);
    assert!(live.dirty);
    let undo = ws.undo(ASSET, changed.revision).unwrap();
    assert_eq!(undo.rgba, initial.rgba);
    assert_eq!(
        summarize_palette(&undo, frame(0))
            .unwrap()
            .transparent_pixels,
        1
    );
    let redo = ws.redo(ASSET, undo.revision).unwrap();
    assert_eq!(summarize_palette(&redo, frame(0)).unwrap(), stats);
    assert_eq!(fs::read(temp.path().join(ASSET)).unwrap(), PNG);
    assert_eq!(
        fs::read(temp.path().join("probe.png.mcmeta")).unwrap(),
        META
    );
}

#[test]
fn stationary_and_invalid_animation_have_explicit_ranges() {
    let temp = tempdir().unwrap();
    let mut ws = install(temp.path(), b"{}");
    let static_asset = ws.open(ASSET).unwrap();
    assert!(static_asset.animation.is_none());
    assert_eq!(
        summarize_palette(&static_asset, frame(0))
            .unwrap()
            .total_pixels,
        12
    );
    assert!(summarize_palette(&static_asset, frame(1)).is_err());
    drop(ws);
    let mut ws = install(temp.path(), br#"{"animation":{"width":3}}"#);
    let invalid_asset = ws.open(ASSET).unwrap();
    assert!(invalid_asset.animation_error.is_some());
    assert!(summarize_palette(&invalid_asset, frame(0)).is_err());
    assert_eq!(
        summarize_palette(&invalid_asset, PaletteScope::SourceSheet)
            .unwrap()
            .total_pixels,
        12
    );
}

fn plain(width: u32, height: u32, rgba: Vec<u8>) -> Snapshot {
    Snapshot {
        asset_id: "plain.png".into(),
        revision: 0,
        width,
        height,
        source_bit_depth: 8,
        rgba,
        animation: None,
        animation_error: None,
        timeline: None,
        can_undo: false,
        can_redo: false,
        writable: true,
        alpha_writable: true,
        read_only_reason: None,
        dirty: false,
    }
}

#[test]
fn does_not_call_a_16bit_preview_an_exact_source_palette() {
    let temp = tempdir().unwrap();
    let mut encoded = Vec::new();
    let mut png = png::Encoder::new(&mut encoded, 1, 1);
    png.set_color(png::ColorType::Rgba);
    png.set_depth(png::BitDepth::Sixteen);
    let mut writer = png.write_header().unwrap();
    writer
        .write_image_data(&[0x12, 0xFF, 0x34, 0xEE, 0x56, 0xDD, 0, 1])
        .unwrap();
    writer.finish().unwrap();
    fs::write(temp.path().join(ASSET), encoded).unwrap();
    let mut ws = Workspace::new(temp.path()).unwrap();
    let snapshot = ws.open(ASSET).unwrap();
    assert_eq!(snapshot.source_bit_depth, 16);
    assert_eq!(snapshot.rgba[3], 0);
    assert_eq!(
        summarize_palette(&snapshot, PaletteScope::SourceSheet)
            .unwrap_err()
            .code(),
        "READ_ONLY"
    );
}

#[test]
fn bounded_histogram_never_returns_a_partial_palette_as_complete() {
    let pixels = (0..(512 * 129) as u32)
        .flat_map(|n| [(n >> 16) as u8, (n >> 8) as u8, n as u8, 255])
        .collect();
    let src = plain(512, 129, pixels);
    assert_eq!(MAX_PALETTE_COLORS, 65_536);
    assert_eq!(
        summarize_palette(&src, PaletteScope::SourceSheet)
            .unwrap_err()
            .code(),
        "LIMIT_EXCEEDED"
    );
    let too_big = plain(1024, 1025, Vec::new());
    assert_eq!(
        summarize_palette(&too_big, PaletteScope::SourceSheet)
            .unwrap_err()
            .code(),
        "LIMIT_EXCEEDED"
    );
    let transparent = plain(1, 1, vec![1, 2, 3, 0]);
    let stats = summarize_palette(&transparent, frame(0)).unwrap();
    assert_eq!(
        (
            stats.total_pixels,
            stats.transparent_pixels,
            stats.distinct_visible_colors
        ),
        (1, 1, 0)
    );
    assert!(stats.colors.is_empty());
}

#[test]
fn saves_opt_in_palette_with_repeatable_order_and_stable_names_and_ids() {
    let root = tempdir().unwrap();
    let pack = tempdir().unwrap();
    let mut ws = install(pack.path(), META);
    let png_revision = ws.open(ASSET).unwrap().revision;
    let path = root.path().join("palettes/project.json");
    let mut store = PaletteStore::open(&path).unwrap();
    assert!(store.snapshot().palette.groups.is_empty());
    assert!(!root.path().join("palettes").exists());

    let a = apply(&mut store, add(None, "#10203080"));
    let group_a = a.group_id.unwrap();
    let s1 = a.swatch_id.unwrap();
    let s2 = apply(&mut store, add(Some(group_a.clone()), "#102030FF"))
        .swatch_id
        .unwrap();
    let other = apply(
        &mut store,
        PaletteAction::CreateGroup {
            name: "Metal".into(),
        },
    );
    let group_b = other.group_id.unwrap();
    let other_swatch = apply(&mut store, add(Some(group_b.clone()), "#10203080"))
        .swatch_id
        .unwrap();
    assert_ne!(s1, other_swatch);
    let before_duplicate = store.snapshot().revision.clone();
    let dup = apply(&mut store, add(Some(group_a.clone()), "#10203080"));
    assert_eq!(dup.swatch_id.as_deref(), Some(s1.as_str()));
    assert_eq!(dup.snapshot.revision, before_duplicate);
    apply(
        &mut store,
        PaletteAction::RenameGroup {
            group_id: group_a.clone(),
            name: "Glass".into(),
        },
    );
    apply(
        &mut store,
        PaletteAction::RenameSwatch {
            group_id: group_a.clone(),
            swatch_id: s1.clone(),
            name: "Tint".into(),
        },
    );
    apply(
        &mut store,
        PaletteAction::ReorderGroups {
            ids: vec![group_b.clone(), group_a.clone()],
        },
    );
    let order = PaletteAction::ReorderSwatches {
        group_id: group_a.clone(),
        ids: vec![s2.clone(), s1.clone()],
    };
    let changed = apply(&mut store, order);
    let reopened = PaletteStore::open(&path).unwrap();
    assert_eq!(&changed.snapshot, reopened.snapshot());
    let groups = &reopened.snapshot().palette.groups;
    assert_eq!(
        (groups[0].id.as_str(), groups[1].id.as_str()),
        (group_b.as_str(), group_a.as_str())
    );
    assert_eq!(groups[1].name, "Glass");
    assert_eq!(groups[1].swatches[0].id, s2);
    assert_eq!(groups[1].swatches[1].id, s1);
    assert_eq!(groups[1].swatches[1].name, "Tint");
    let persisted = fs::read_to_string(&path).unwrap();
    assert!(!persisted.contains("revision"));
    let current = store.snapshot().revision.clone();
    assert_eq!(
        store
            .apply(&current, add(Some(group_a.clone()), "#12345600"))
            .unwrap_err()
            .code(),
        "INVALID_PALETTE",
    );
    assert_eq!(
        store
            .apply(
                &current,
                PaletteAction::ReorderSwatches {
                    group_id: group_a,
                    ids: vec![s2.clone(), s2],
                }
            )
            .unwrap_err()
            .code(),
        "INVALID_PALETTE",
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), persisted);
    assert_eq!(fs::read(pack.path().join(ASSET)).unwrap(), PNG);
    assert_eq!(
        fs::read(pack.path().join("probe.png.mcmeta")).unwrap(),
        META
    );
    assert_eq!(ws.cached_revision(ASSET), Some(png_revision));
}

#[test]
fn rejects_a_conflicting_saved_edit_or_unknown_format_without_overwriting_it() {
    let root = tempdir().unwrap();
    let path = root.path().join("palette.json");
    let mut store = PaletteStore::open(&path).unwrap();
    let first = apply(&mut store, add(None, "#123456FF"));
    let original = first.snapshot.revision.clone();
    let mut stale = PaletteStore::open(&path).unwrap();
    let external = fs::read_to_string(&path)
        .unwrap()
        .replace("#123456FF", "#ABCDEF80");
    fs::write(&path, &external).unwrap();
    assert_eq!(
        stale
            .apply(&original, add(None, "#CAFEBEFF"))
            .unwrap_err()
            .code(),
        "PALETTE_CONFLICT"
    );
    assert_eq!(stale.snapshot().revision, original);
    let mut fresh = PaletteStore::open(&path).unwrap();
    assert_ne!(fresh.snapshot().revision, original);
    assert_eq!(
        fresh
            .apply(&original, add(None, "#CAFEBEFF"))
            .unwrap_err()
            .code(),
        "PALETTE_CONFLICT"
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), external);

    let future = r#"{"schemaVersion":2,"groups":[]}"#;
    fs::write(&path, future).unwrap();
    assert_eq!(
        PaletteStore::open(&path).unwrap_err().code(),
        "INVALID_PALETTE"
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), future);
}

#[test]
fn two_writers_from_an_empty_palette_never_overwrite_a_winner() {
    let root = tempdir().unwrap();
    let path = root.path().join("palette.json");
    let mut a = PaletteStore::open(&path).unwrap();
    let mut b = PaletteStore::open(&path).unwrap();
    let sync = Barrier::new(2);
    let (x, y) = thread::scope(|scope| {
        let left = scope.spawn(|| {
            sync.wait();
            a.apply("empty", add(None, "#ABCDEF80"))
        });
        sync.wait();
        let right = b.apply("empty", add(None, "#123456FF"));
        (left.join().unwrap(), right)
    });
    let (winner, conflict) = match (x, y) {
        (Ok(winner), Err(conflict)) | (Err(conflict), Ok(winner)) => (winner, conflict),
        pair => panic!("expected one winner and one conflict: {pair:?}"),
    };
    assert_eq!(conflict.code(), "PALETTE_CONFLICT");
    assert_eq!(
        &winner.snapshot,
        PaletteStore::open(&path).unwrap().snapshot()
    );
}

#[test]
fn gui_wire_revision_and_no_op_receipt() {
    let root = tempdir().unwrap();
    let mut store = PaletteStore::open(root.path().join("palette.json")).unwrap();
    let action: PaletteAction =
        serde_json::from_value(json!({"kind":"addSwatch","groupId":null,"rgba":"#a0b0c080"}))
            .unwrap();
    let first = apply(&mut store, action);
    let wire = serde_json::to_value(&first).unwrap();
    assert_eq!(wire["revision"], first.snapshot.revision);
    assert_eq!(wire["schemaVersion"], 1);
    assert_eq!(wire["groupId"], first.group_id.as_deref().unwrap());
    assert_eq!(wire["swatchId"], first.swatch_id.as_deref().unwrap());
    assert_eq!(wire["groups"][0]["swatches"][0]["rgba"], "#A0B0C080");
    let reorder: PaletteAction = serde_json::from_value(
        json!({"kind":"reorderSwatches","groupId":first.group_id,"ids":[first.swatch_id]}),
    )
    .unwrap();
    let noop = apply(&mut store, reorder);
    assert_eq!(first.snapshot, noop.snapshot);
}

#[test]
#[ignore = "manual optimized palette scan timing"]
fn palette_scan_timing() {
    use std::{hint::black_box, time::Instant};

    for edge in [64, 512] {
        let src = plain(
            edge,
            edge,
            (0..edge * edge)
                .flat_map(|n| [n as u8, (n % 16) as u8, 87, 255])
                .collect(),
        );
        for _ in 0..4 {
            black_box(summarize_palette(&src, PaletteScope::SourceSheet).unwrap());
        }
        let mut times: Vec<_> = (0..30)
            .map(|_| {
                let start = Instant::now();
                black_box(summarize_palette(&src, PaletteScope::SourceSheet).unwrap());
                start.elapsed()
            })
            .collect();
        times.sort_unstable();
        println!(
            "{edge}x{edge} snapshot scan only: p50={:?} p95={:?}, 30 runs after warmup",
            times[14], times[28],
        );
    }
}
