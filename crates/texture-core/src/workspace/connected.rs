//! Offline UV-space preview of LDLib 1.0.33.b's single-face quadrant rule.

use super::{Document, Workspace};
use crate::{Error, Result};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ConnectedPattern {
    Wall,
    Outer,
    Inner,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectedPreview {
    format: &'static str,
    pattern: ConnectedPattern,
    base: Sheet,
    atlas: Sheet,
    tile_size: u32,
    cells: [Option<[Quadrant; 4]>; 9],
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Sheet {
    asset_id: String,
    revision: u64,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Source {
    Base,
    Atlas,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
struct Quadrant {
    source: Source,
    x: u32,
    y: u32,
}

fn atlas_id(base: &str, meta: Option<&[u8]>) -> Result<String> {
    let unsupported = || Error::UnsupportedConnection("这张材质没有 LDLib 连接规则。".into());
    let value: serde_json::Value = serde_json::from_slice(meta.ok_or_else(unsupported)?)
        .map_err(|_| Error::InvalidConnection("无法解析该 PNG 的 .mcmeta。".into()))?;
    let location = value
        .pointer("/ldlib/connection")
        .ok_or_else(unsupported)?
        .as_str()
        .ok_or_else(|| {
            Error::InvalidConnection("ldlib.connection 必须是资源标识字符串。".into())
        })?;
    let (ns, path) = location.split_once(':').unwrap_or(("minecraft", location));
    let valid = |part: &str| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
            })
    };
    if !valid(ns) || !path.split('/').all(valid) {
        return Err(Error::InvalidConnection(
            "ldlib.connection 不是有效的材质资源标识。".into(),
        ));
    }
    // Resolve inside the same pack even when the selected workspace is a source checkout.
    let parts: Vec<_> = base.split('/').collect();
    let i = (0..parts.len())
        .rev()
        .find(|&i| {
            parts[i] == "assets" && parts.get(i + 2) == Some(&"textures") && i + 3 < parts.len()
        })
        .ok_or_else(|| {
            Error::UnsupportedConnection("请从包含 assets 的资源包中打开基图。".into())
        })?;
    let root = parts[..=i].join("/");
    Ok(format!("{root}/{ns}/textures/{path}.png"))
}

fn sheet(doc: &Document, max: u32) -> Result<Sheet> {
    let s = &doc.current;
    // Editing must preserve ancillary chunks; preview only needs exact decoded channels.
    if s.animation.is_some() || s.animation_error.is_some() || !doc.exact_rgb8 {
        return Err(Error::UnsupportedConnection(
            "仅支持可保真读取的静态 RGB8 或 RGBA8 材质。".into(),
        ));
    }
    if s.width != s.height || s.width < 2 || s.width % 2 != 0 || s.width > max {
        return Err(Error::InvalidConnection(format!(
            "材质必须是偶数边长的正方形，最大 {max} px。"
        )));
    }
    Ok(Sheet {
        asset_id: s.asset_id.clone(),
        revision: s.revision,
        width: s.width,
        height: s.height,
        rgba: s.rgba.clone(),
    })
}

// TL, TR, BL, BR in source UV coordinates; diagonal alone never connects.
fn quadrant(i: usize, vertical: bool, horizontal: bool, diagonal: bool, size: u32) -> Quadrant {
    let half = size / 2;
    if !(vertical || horizontal) {
        return Quadrant {
            source: Source::Base,
            x: i as u32 % 2 * half,
            y: i as u32 / 2 * half,
        };
    }
    let offset = [0, 1, 4, 5][i];
    let tile = if vertical && horizontal && diagonal {
        offset
    } else {
        offset + u32::from(vertical) * 2 + u32::from(horizontal) * 8
    };
    Quadrant {
        source: Source::Atlas,
        x: tile % 4 * half,
        y: tile / 4 * half,
    }
}

fn layout(pattern: ConnectedPattern, size: u32) -> [Option<[Quadrant; 4]>; 9] {
    let mask = match pattern {
        ConnectedPattern::Wall => [true; 9],
        ConnectedPattern::Outer => [false, true, false, false, true, true, false, false, false],
        ConnectedPattern::Inner => [true, true, false, true, true, true, true, true, true],
    };
    let has =
        |x: i32, y: i32| (0..3).contains(&x) && (0..3).contains(&y) && mask[(3 * y + x) as usize];
    std::array::from_fn(|n| {
        mask[n].then(|| {
            let x = (n % 3) as i32;
            let y = (n / 3) as i32;
            std::array::from_fn(|i| {
                let dx = if i % 2 == 0 { -1 } else { 1 };
                let dy = if i < 2 { -1 } else { 1 };
                quadrant(i, has(x, y + dy), has(x + dx, y), has(x + dx, y + dy), size)
            })
        })
    })
}

impl Workspace {
    pub fn connected_preview(
        &mut self,
        asset_id: &str,
        expected_revision: u64,
        pattern: ConnectedPattern,
    ) -> Result<ConnectedPreview> {
        let id = self.ensure_open(asset_id)?;
        let doc = &self.documents[&id];
        doc.check_revision(expected_revision)?;
        doc.check_disk(&self.root)?;
        let target = atlas_id(&id, doc.initial_metadata.as_deref())?;
        let base = sheet(doc, 128)?;
        let id = self
            .ensure_open_preserving(&target, Some(&id))
            .map_err(|err| match err {
                Error::Io(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    Error::MissingConnectionAtlas(format!("缺少连接副图：{target}"))
                }
                other => other,
            })?;
        let doc = &self.documents[&id];
        doc.check_disk(&self.root)?;
        let atlas = sheet(doc, 256)?;
        let size = base.width;
        if atlas.width != size * 2 {
            return Err(Error::InvalidConnection(
                "连接副图的宽高必须各为基图的两倍。".into(),
            ));
        }
        Ok(ConnectedPreview {
            format: "ldlib.connection",
            pattern,
            base,
            atlas,
            tile_size: size,
            cells: layout(pattern, size),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PixelEdit, publish_new_png};
    use std::fs;

    fn ids(quads: [Quadrant; 4]) -> [u32; 4] {
        quads.map(|q| match q.source {
            Source::Base => 16 + q.y / 8 * 2 + q.x / 8,
            Source::Atlas => q.y / 8 * 4 + q.x / 8,
        })
    }

    #[test]
    fn uv_rules_match_ldlib_quadrants() {
        // Explicit single face masks: center, N, S, W, E, NE diagonal.
        for (n, s, w, e, ne, expected) in [
            (false, false, false, false, false, [16, 17, 18, 19]),
            (false, false, false, false, true, [16, 17, 18, 19]),
            (false, false, false, true, false, [16, 9, 18, 13]),
            (true, false, false, false, false, [2, 3, 18, 19]),
            (true, false, false, true, false, [2, 11, 18, 13]),
            (true, false, false, true, true, [2, 1, 18, 13]),
            (false, true, true, false, false, [8, 17, 14, 7]),
        ] {
            let actual = [
                quadrant(0, n, w, false, 16),
                quadrant(1, n, e, ne, 16),
                quadrant(2, s, w, false, 16),
                quadrant(3, s, e, false, 16),
            ];
            assert_eq!(ids(actual), expected);
        }
        let wall = layout(ConnectedPattern::Wall, 16);
        assert_eq!(ids(wall[4].unwrap()), [0, 1, 4, 5]);
        assert_eq!(
            ids(layout(ConnectedPattern::Inner, 16)[4].unwrap()),
            [0, 11, 4, 5]
        );
        assert_eq!(
            ids(layout(ConnectedPattern::Outer, 16)[4].unwrap()),
            [2, 11, 18, 13]
        );
    }

    const BASE: &str = "assets/gtceu/textures/block/glass.png";
    const ATLAS: &str = "assets/gtceu/textures/block/glass_ctm.png";
    const META: &[u8] = br#"{"ldlib":{"connection":"gtceu:block/glass_ctm"}}"#;

    fn image(root: &std::path::Path, id: &str, size: u32, marker: u8) {
        let path = root.join(id);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let rgba = (0..size * size)
            .flat_map(|i| [(i % size) as u8, (i / size) as u8, marker, 255])
            .collect::<Vec<_>>();
        publish_new_png(&path, size, size, &rgba).unwrap();
    }

    #[test]
    fn previews_both_source_seam_pixels_and_live_draft_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        image(root, BASE, 16, 12);
        image(root, ATLAS, 32, 42);
        fs::write(root.join(format!("{BASE}.mcmeta")), META).unwrap();
        let before = fs::read(root.join(ATLAS)).unwrap();
        let mut ws = Workspace::new(root).unwrap();
        let base = ws.open(BASE).unwrap();
        let view = ws
            .connected_preview(BASE, base.revision, ConnectedPattern::Wall)
            .unwrap();
        assert_eq!(view.base.asset_id, BASE);
        assert_eq!(view.atlas.asset_id, ATLAS);
        let left = view.cells[4].unwrap()[1];
        let right = view.cells[5].unwrap()[0];
        let locate = |q: Quadrant, dx: u32, dy: u32| {
            assert_eq!(q.source, Source::Atlas);
            let i = (((q.y + dy) * 32 + q.x + dx) * 4) as usize;
            &view.atlas.rgba[i..i + 4]
        };
        assert_eq!(locate(left, 7, 4), [15, 4, 42, 255]);
        assert_eq!(locate(right, 0, 4), [0, 4, 42, 255]);
        let changed = ws
            .edit(
                ATLAS,
                view.atlas.revision,
                &[PixelEdit {
                    x: 15,
                    y: 4,
                    rgba: [49, 57, 92, 128],
                }],
            )
            .unwrap();
        let current = ws
            .connected_preview(BASE, base.revision, ConnectedPattern::Wall)
            .unwrap();
        assert_eq!(current.atlas.revision, changed.revision);
        assert_eq!(
            &current.atlas.rgba[(4 * 32 + 15) * 4..(4 * 32 + 16) * 4],
            [49, 57, 92, 128]
        );
        assert_eq!(fs::read(root.join(ATLAS)).unwrap(), before);
        assert_eq!(
            ws.connected_preview(BASE, base.revision + 7, ConnectedPattern::Wall)
                .unwrap_err()
                .code(),
            "STALE_REVISION"
        );
        fs::write(root.join(format!("{BASE}.mcmeta")), b"{}").unwrap();
        assert_eq!(
            ws.connected_preview(BASE, base.revision, ConnectedPattern::Wall)
                .unwrap_err()
                .code(),
            "EXTERNAL_CHANGE"
        );
    }

    #[test]
    fn previews_exact_read_only_pngs_but_rejects_quantized_sources() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        image(root, BASE, 16, 1);
        fs::write(root.join(format!("{BASE}.mcmeta")), META).unwrap();
        let path = root.join(ATLAS);
        let pixel = [16, 31, 62, 127];
        let write_atlas = |depth| {
            let mut encoder = png::Encoder::new(fs::File::create(&path).unwrap(), 32, 32);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(depth);
            encoder
                .add_itxt_chunk("Description".into(), "Author metadata".into())
                .unwrap();
            let data = match depth {
                png::BitDepth::Eight => pixel.repeat(32 * 32),
                _ => [16, 0, 31, 0, 62, 0, 127, 0].repeat(32 * 32),
            };
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&data)
                .unwrap();
        };
        write_atlas(png::BitDepth::Eight);
        let before = fs::read(&path).unwrap();
        let mut ws = Workspace::new(root).unwrap();
        let atlas = ws.open(ATLAS).unwrap();
        assert!(!atlas.writable);
        let base = ws.open(BASE).unwrap();
        let preview = ws
            .connected_preview(BASE, base.revision, ConnectedPattern::Wall)
            .unwrap();
        assert_eq!(preview.atlas.rgba, pixel.repeat(32 * 32));
        assert_eq!(fs::read(&path).unwrap(), before);

        write_atlas(png::BitDepth::Sixteen);
        ws.reload(ATLAS, atlas.revision).unwrap();
        assert_eq!(
            ws.connected_preview(BASE, base.revision, ConnectedPattern::Wall)
                .unwrap_err()
                .code(),
            "CTM_UNSUPPORTED"
        );
    }

    #[test]
    fn detects_unsupported_missing_invalid_and_pack_relative_targets() {
        assert_eq!(
            atlas_id(
                "src/main/resources/assets/probe/textures/block/test.png",
                Some(META)
            )
            .unwrap(),
            "src/main/resources/assets/gtceu/textures/block/glass_ctm.png"
        );
        for bad in [
            "../bad",
            "bad:../bad",
            "http://host/x",
            "x:/z",
            "x:a//b",
            "x:X",
            "x:a\\b",
        ] {
            let buf = serde_json::to_vec(&serde_json::json!({"ldlib":{"connection":bad}})).unwrap();
            assert_eq!(
                atlas_id(BASE, Some(&buf)).unwrap_err().code(),
                "CTM_INVALID"
            );
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        image(root, BASE, 16, 1);
        let mut ws = Workspace::new(root).unwrap();
        let mut base = ws.open(BASE).unwrap();
        assert_eq!(
            ws.connected_preview(BASE, base.revision, ConnectedPattern::Wall)
                .unwrap_err()
                .code(),
            "CTM_UNSUPPORTED"
        );
        fs::write(root.join(format!("{BASE}.mcmeta")), META).unwrap();
        base = ws.reload(BASE, base.revision).unwrap();
        assert_eq!(
            ws.connected_preview(BASE, base.revision, ConnectedPattern::Wall)
                .unwrap_err()
                .code(),
            "CTM_ATLAS_MISSING"
        );
        image(root, ATLAS, 16, 2);
        assert_eq!(
            ws.connected_preview(BASE, base.revision, ConnectedPattern::Wall)
                .unwrap_err()
                .code(),
            "CTM_INVALID"
        );
    }
    #[test]
    fn opening_atlas_cannot_evict_its_own_source_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        image(root, BASE, 16, 12);
        image(root, ATLAS, 32, 42);
        fs::write(root.join(format!("{BASE}.mcmeta")), META).unwrap();
        let mut ws = Workspace::new(root).unwrap();
        for i in 0..super::super::MAX_OPEN - 1 {
            let id = format!("other{i}.png");
            image(root, &id, 2, 5);
            let r = ws.open(&id).unwrap().revision;
            ws.edit(
                &id,
                r,
                &[PixelEdit {
                    x: 0,
                    y: 0,
                    rgba: [3, 4, 5, 6],
                }],
            )
            .unwrap();
        }
        let base = ws.open(BASE).unwrap();
        assert_eq!(
            ws.connected_preview(BASE, base.revision, ConnectedPattern::Wall)
                .unwrap_err()
                .code(),
            "LIMIT_EXCEEDED"
        );
        assert_eq!(ws.cached_revision(BASE), Some(base.revision));
    }
}
