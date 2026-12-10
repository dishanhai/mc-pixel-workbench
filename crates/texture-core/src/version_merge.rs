//! Byte-preserving comparison and conservative three-way merge of one texture pair.

use crate::{animation, png_io, workspace, Animation, Error, Result};
use serde::Serialize;
use std::path::Path;

const MAX_MARKERS: usize = 256;
const MAX_COMPARE_PIXELS: usize = 65_536;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TexturePair {
    pub png: Vec<u8>,
    pub sidecar: Option<Vec<u8>>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Status {
    Identical,
    OneSided,
    Mergeable,
    Conflict,
    TwoWay,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionComparison {
    status: Status,
    reason: &'static str,
    base: Option<Sheet>,
    ours: Option<Sheet>,
    theirs: Option<Sheet>,
    conflict_count: usize,
    conflicts: Vec<Conflict>,
    has_candidate: bool,
    #[serde(skip)]
    candidate: Option<TexturePair>,
}

impl VersionComparison {
    /// In-memory candidate only; comparing never changes a file.
    pub fn candidate(&self) -> Option<&TexturePair> {
        self.candidate.as_ref()
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Sheet {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    exact_rgba: bool,
    read_only_reason: Option<String>,
    sidecar_bytes: Option<usize>,
    frame_width: Option<u32>,
    frame_height: Option<u32>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Conflict {
    x: u32,
    y: u32,
    source_frame: Option<u32>,
    frame_x: u32,
    frame_y: u32,
}

struct Inputs<'p> {
    pair: &'p TexturePair,
    pixels: png_io::Decoded,
    animation: std::result::Result<Option<Animation>, String>,
}

impl<'p> Inputs<'p> {
    fn load(pair: &'p TexturePair) -> Result<Self> {
        if pair.png.len() as u64 > png_io::MAX_PNG_BYTES
            || pair
                .sidecar
                .as_ref()
                .is_some_and(|b| b.len() as u64 > workspace::MAX_METADATA_BYTES)
        {
            return Err(Error::Limit(
                "PNG or .png.mcmeta exceeds the version comparison limit.".into(),
            ));
        }
        let pixels = png_io::decode(&pair.png)?;
        let animation = animation::parse(pair.sidecar.as_deref(), pixels.width, pixels.height);
        Ok(Self {
            pair,
            pixels,
            animation,
        })
    }

    fn layout(&self) -> (u32, u32, Option<(u32, u32)>) {
        let frame = self.animation.as_ref().ok().and_then(Option::as_ref);
        (
            self.pixels.width,
            self.pixels.height,
            frame.map(|a| (a.frame_width, a.frame_height)),
        )
    }

    fn sheet(self) -> Sheet {
        let (_, _, frame) = self.layout();
        let read_only_reason = if let Err(error) = self.animation {
            Some(format!("动画侧车无效：{error}"))
        } else if self.pixels.source_bit_depth > 8 {
            Some("源图超过 8 位，此处仅展示降位预览，不参与逐像素合并。".into())
        } else if !self.pixels.exact_rgb8 {
            Some("不是 RGB8/RGBA8，仅用于预览，不参与逐像素合并。".into())
        } else {
            self.pixels
                .read_only_reason
                .map(|_| "源 PNG 含无法无损重编码的区块或交错格式，仅用于比较或完整复制。".into())
        };
        Sheet {
            width: self.pixels.width,
            height: self.pixels.height,
            rgba: self.pixels.rgba,
            exact_rgba: self.pixels.exact_rgb8,
            read_only_reason,
            sidecar_bytes: self.pair.sidecar.as_ref().map(Vec::len),
            frame_width: frame.map(|f| f.0),
            frame_height: frame.map(|f| f.1),
        }
    }
}

/// Return a new copy of a validated complete pair. A missing companion is not a
/// request to delete an existing file and the publisher never replaces either path.
pub fn publish_version_pair(path: &Path, pair: &TexturePair) -> Result<bool> {
    let source = Inputs::load(pair)?;
    source.animation.map_err(Error::InvalidEdit)?;
    workspace::publish_texture_files(path, &pair.png, pair.sidecar.as_deref())?;
    Ok(pair.sidecar.is_some())
}

/// A None base is two-way only, whether ancestry is unknown or its PNG was absent.
/// Missing sides must mean a complete pair is absent, not an unverified/read failure.
pub fn compare_versions(
    base: Option<&TexturePair>,
    ours: Option<&TexturePair>,
    theirs: Option<&TexturePair>,
) -> Result<VersionComparison> {
    fn load(pair: &TexturePair) -> Result<Inputs<'_>> {
        let input = Inputs::load(pair)?;
        if input.pixels.rgba.len() / 4 > MAX_COMPARE_PIXELS {
            return Err(Error::Limit(format!(
                "版本对照每张源图最多支持 {MAX_COMPARE_PIXELS} 像素，不会缩放源图。"
            )));
        }
        Ok(input)
    }
    let base = base.map(load).transpose()?;
    let ours = ours.map(load).transpose()?;
    let theirs = theirs.map(load).transpose()?;
    let mut r = decide(base.as_ref(), ours.as_ref(), theirs.as_ref())?;
    r.base = base.map(Inputs::sheet);
    r.ours = ours.map(Inputs::sheet);
    r.theirs = theirs.map(Inputs::sheet);
    Ok(r)
}

fn decision(
    status: Status,
    reason: &'static str,
    candidate: Option<TexturePair>,
) -> VersionComparison {
    VersionComparison {
        status,
        reason,
        base: None,
        ours: None,
        theirs: None,
        conflict_count: 0,
        conflicts: Vec::new(),
        has_candidate: candidate.is_some(),
        candidate,
    }
}

fn usable_copy(input: Option<&Inputs<'_>>) -> Option<TexturePair> {
    input
        .filter(|s| s.animation.is_ok())
        .map(|s| s.pair.clone())
}

fn decide(
    base: Option<&Inputs<'_>>,
    ours: Option<&Inputs<'_>>,
    theirs: Option<&Inputs<'_>>,
) -> Result<VersionComparison> {
    use Status::*;
    let Some(base) = base else {
        return Ok(decision(
            TwoWay,
            "没有可用的共同祖先材质，不能自动合并。",
            None,
        ));
    };
    let original = base.pair;
    let a = ours.map(|s| s.pair);
    let b = theirs.map(|s| s.pair);
    if a == b {
        let reason = if a.is_none() {
            "两边都没有此材质，不生成删除操作。"
        } else {
            "两边 PNG 与侧车字节相同。"
        };
        return Ok(decision(Identical, reason, usable_copy(ours)));
    }
    if a == Some(original) || b == Some(original) {
        let changed = if a == Some(original) { theirs } else { ours };
        let reason = if changed.is_some() {
            "只有一边修改，候选保留该侧完整文件对。"
        } else {
            "只有一边删除，不生成删除操作。"
        };
        return Ok(decision(OneSided, reason, usable_copy(changed)));
    }
    let (Some(ours), Some(theirs)) = (ours, theirs) else {
        return Ok(decision(
            Conflict,
            "一边删除、一边修改，不能将不同侧的文件混用。",
            None,
        ));
    };
    if [base, ours, theirs].iter().any(|s| s.animation.is_err()) {
        return Ok(decision(
            Conflict,
            "至少一份动画侧车不可验证，不能自动合并。",
            None,
        ));
    }
    let layout = base.layout();
    if ours.layout() != layout || theirs.layout() != layout {
        return Ok(decision(
            Conflict,
            "画布或动画源帧布局变化，必须选择完整文件对。",
            None,
        ));
    }
    let formats = (
        &base.pixels.format,
        &ours.pixels.format,
        &theirs.pixels.format,
    );
    if formats.0.is_none() || formats.0 != formats.1 || formats.0 != formats.2 {
        return Ok(decision(
            Conflict,
            "PNG 格式或颜色信息不同，或无法保真重编码，不能逐像素合并。",
            None,
        ));
    }
    let a_meta = &ours.pair.sidecar;
    let b_meta = &theirs.pair.sidecar;
    let old_meta = &base.pair.sidecar;
    let sidecar = if a_meta == b_meta || b_meta == old_meta {
        a_meta
    } else if a_meta == old_meta {
        b_meta
    } else {
        return Ok(decision(
            Conflict,
            "动画时序或未识别的侧车字段发生冲突，不能拼接侧车。",
            None,
        ));
    };
    // Even agreeing on a sidecar modification does not establish that unknown
    // renderer settings can be combined with a third party's pixel mutations.
    if sidecar != old_meta && !timing_only(old_meta, sidecar) {
        return Ok(decision(
            Conflict,
            "侧车包含无法确认的改动，必须选择完整文件对。",
            None,
        ));
    }

    let mut result = decision(
        Mergeable,
        "双方像素改动互不重叠或结果一致；保留完全一致或单侧修改的动画时序。",
        None,
    );
    let mut merged = Vec::with_capacity(base.pixels.rgba.len());
    for (i, ((original, a), b)) in base
        .pixels
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(ours.pixels.rgba.as_chunks::<4>().0)
        .zip(theirs.pixels.rgba.as_chunks::<4>().0)
        .enumerate()
    {
        if a == b || b == original {
            merged.extend_from_slice(a);
        } else if a == original {
            merged.extend_from_slice(b);
        } else {
            result.conflict_count += 1;
            if result.conflicts.len() < MAX_MARKERS {
                result.conflicts.push(marker(i as u32, layout));
            }
        }
    }
    if result.conflict_count > 0 {
        result.status = Conflict;
        result.reason = "双方修改了同一源像素且值不同，包括透明像素的 RGB。";
    } else {
        let pixels = [ours, theirs, base]
            .into_iter()
            .find(|s| s.pixels.rgba == merged);
        let png = if let Some(input) = pixels {
            input.pair.png.clone()
        } else {
            png_io::encode_preserving(
                layout.0,
                layout.1,
                &merged,
                formats.0.as_ref().expect("checked format"),
            )?
        };
        result.candidate = Some(TexturePair {
            png,
            sidecar: sidecar.clone(),
        });
        result.has_candidate = true;
    }
    Ok(result)
}

fn marker(index: u32, (width, _, frame): (u32, u32, Option<(u32, u32)>)) -> Conflict {
    let (x, y) = (index % width, index / width);
    let (source_frame, frame_x, frame_y) = if let Some((w, h)) = frame {
        (Some(y / h * (width / w) + x / w), x % w, y % h)
    } else {
        (None, x, y)
    };
    Conflict {
        x,
        y,
        source_frame,
        frame_x,
        frame_y,
    }
}

/// Restrict composable changes to known timing keys. Unknown material metadata
/// can pass through byte-for-byte but is never inferred safe to change.
fn timing_only(base: &Option<Vec<u8>>, changed: &Option<Vec<u8>>) -> bool {
    fn stripped(sidecar: &Option<Vec<u8>>) -> Option<serde_json::Value> {
        let mut value: serde_json::Value = serde_json::from_slice(sidecar.as_ref()?).ok()?;
        let animation = value.get_mut("animation")?.as_object_mut()?;
        if animation
            .get("frames")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|frames| {
                frames.iter().any(|f| {
                    f.as_object()
                        .is_some_and(|obj| obj.keys().any(|k| k != "index" && k != "time"))
                })
            })
        {
            return None;
        }
        for key in ["frametime", "frames", "interpolate"] {
            animation.remove(key);
        }
        Some(value)
    }
    stripped(base)
        .zip(stripped(changed))
        .is_some_and(|(a, b)| a == b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Cursor};

    fn pair(w: u32, h: u32, marker: &[(usize, [u8; 4])], sidecar: Option<&[u8]>) -> TexturePair {
        let mut rgba = vec![0; (w * h * 4) as usize];
        for (index, value) in marker {
            rgba[index * 4..index * 4 + 4].copy_from_slice(value);
        }
        TexturePair {
            png: png_io::encode_rgba(w, h, &rgba).unwrap(),
            sidecar: sidecar.map(<[u8]>::to_vec),
        }
    }

    #[test]
    fn disjoint_edits_are_symmetric_and_preserve_hidden_rgba() {
        let base = pair(4, 2, &[], None);
        let a = pair(4, 2, &[(0, [12, 21, 39, 0]), (1, [2, 3, 5, 6])], None);
        let b = pair(4, 2, &[(3, [51, 7, 1, 127]), (1, [2, 3, 5, 6])], None);
        let r = compare_versions(Some(&base), Some(&a), Some(&b)).unwrap();
        let reverse = compare_versions(Some(&base), Some(&b), Some(&a)).unwrap();
        assert_eq!(r.status, Status::Mergeable);
        assert_eq!(r.candidate(), reverse.candidate());
        let merged = png_io::decode(&r.candidate().unwrap().png).unwrap();
        assert_eq!(
            &merged.rgba[..16],
            &[12, 21, 39, 0, 2, 3, 5, 6, 0, 0, 0, 0, 51, 7, 1, 127]
        );
    }

    #[test]
    fn conflict_marks_full_sheet_and_physical_frame_not_playback_step() {
        let meta = Some(br#"{"animation":{"width":2,"height":2,"frames":[0,0,3]}}"#.as_slice());
        let base = pair(4, 4, &[], meta);
        let a = pair(4, 4, &[(14, [1, 2, 3, 0])], meta);
        let b = pair(4, 4, &[(14, [1, 2, 4, 0])], meta);
        let r = compare_versions(Some(&base), Some(&a), Some(&b)).unwrap();
        assert_eq!(r.status, Status::Conflict);
        assert_eq!(r.conflict_count, 1);
        assert_eq!(
            r.conflicts,
            vec![Conflict {
                x: 2,
                y: 3,
                source_frame: Some(3),
                frame_x: 0,
                frame_y: 1
            }]
        );
        assert!(r.candidate().is_none());
        let wire = serde_json::to_value(r).unwrap();
        assert!(wire.get("candidate").is_none());
        assert_eq!(wire["conflicts"][0]["sourceFrame"], 3);
    }

    #[test]
    fn timing_and_pixel_changes_keep_exact_complete_pair_bytes() {
        let source = br#"{"animation":{"frames":[0,1]},"unknown":{"keep":"verbatim"}}"#;
        let timing =
            br#"{"unknown":{"keep":"verbatim"},"animation":{"frames":[0,0,1], "frametime":2}}"#;
        let base = pair(2, 4, &[], Some(source));
        let timed = pair(2, 4, &[], Some(timing));
        let painted = pair(2, 4, &[(3, [111, 2, 3, 128])], Some(source));
        let r = compare_versions(Some(&base), Some(&timed), Some(&painted)).unwrap();
        assert_eq!(r.status, Status::Mergeable);
        let merged = r.candidate().unwrap();
        assert_eq!(merged.png, painted.png);
        assert_eq!(merged.sidecar.as_deref(), Some(timing.as_slice()));
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("copy.png");
        let meta = dir.path().join("copy.png.mcmeta");
        fs::write(&meta, b"occupied").unwrap();
        assert!(publish_version_pair(&png, merged).is_err());
        assert!(!png.exists());
        assert_eq!(fs::read(&meta).unwrap(), b"occupied");
        fs::remove_file(&meta).unwrap();
        assert!(publish_version_pair(&png, merged).unwrap());
        assert!(publish_version_pair(&png, merged).is_err());
        assert_eq!(fs::read(&png).unwrap(), painted.png);
        assert_eq!(fs::read(&meta).unwrap(), timing);
    }

    #[test]
    fn divergent_metadata_layout_and_deletion_never_mix_versions() {
        let m0 = br#"{"animation":{"frames":[0,1]}}"#;
        let m1 = br#"{"animation":{"frames":[1,0]}}"#;
        let m2 = br#"{"animation":{"frames":[1,1,0]}}"#;
        let base = pair(2, 4, &[], Some(m0));
        let a = pair(2, 4, &[(0, [1, 1, 1, 255])], Some(m1));
        let b = pair(2, 4, &[(1, [1, 1, 1, 255])], Some(m2));
        assert_eq!(
            compare_versions(Some(&base), Some(&a), Some(&b))
                .unwrap()
                .status,
            Status::Conflict
        );
        assert_eq!(
            compare_versions(Some(&base), None, Some(&b))
                .unwrap()
                .status,
            Status::Conflict
        );
        let one_deleted = compare_versions(Some(&base), None, Some(&base)).unwrap();
        assert_eq!(one_deleted.status, Status::OneSided);
        assert!(one_deleted.candidate().is_none());
        let identical = compare_versions(Some(&base), Some(&a), Some(&a)).unwrap();
        assert_eq!(identical.status, Status::Identical);
        assert_eq!(identical.candidate(), Some(&a));
        let opaque_sidecar = pair(
            2,
            4,
            &[],
            Some(br#"{"animation":{"frames":[0,1]},"renderer":true}"#),
        );
        assert_eq!(
            compare_versions(Some(&base), Some(&opaque_sidecar), Some(&b))
                .unwrap()
                .status,
            Status::Conflict
        );
        let base_four = pair(2, 8, &[], Some(br#"{"animation":{}}"#));
        let a_five = pair(2, 10, &[(18, [2, 0, 0, 255])], Some(br#"{"animation":{}}"#));
        let b_five = pair(2, 10, &[(19, [0, 0, 2, 255])], Some(br#"{"animation":{}}"#));
        let f4 = compare_versions(Some(&base_four), Some(&a_five), Some(&b_five)).unwrap();
        assert_eq!(f4.status, Status::Conflict);
        assert!(f4.candidate().is_none());
        let no_unique = compare_versions(None, Some(&a_five), Some(&b_five)).unwrap();
        assert_eq!(no_unique.status, Status::TwoWay);
        assert!(no_unique.candidate().is_none());
    }

    fn special_png(value: u8, bit16: bool) -> TexturePair {
        let mut png = Vec::new();
        let mut enc = png::Encoder::new(Cursor::new(&mut png), 2, 1);
        enc.set_color(png::ColorType::Rgba);
        if bit16 {
            enc.set_depth(png::BitDepth::Sixteen);
            enc.write_header()
                .unwrap()
                .write_image_data(&[2, value, 0, 0, 0, 0, 255, 255].repeat(2))
                .unwrap();
        } else {
            enc.set_depth(png::BitDepth::Eight);
            enc.add_itxt_chunk("Author".into(), "Texture example".into())
                .unwrap();
            enc.write_header()
                .unwrap()
                .write_image_data(&[2, value, 0, 255].repeat(2))
                .unwrap();
        }
        TexturePair { png, sidecar: None }
    }

    #[test]
    fn lossy_and_metadata_unwritable_pngs_are_not_auto_mixed() {
        for bit16 in [true, false] {
            let base = special_png(0, bit16);
            let a = special_png(1, bit16);
            let b = special_png(2, bit16);
            let r = compare_versions(Some(&base), Some(&a), Some(&b)).unwrap();
            assert_eq!(r.status, Status::Conflict);
            let view = r.base.unwrap();
            assert_eq!(view.exact_rgba, !bit16);
            assert!(view.read_only_reason.is_some());
            assert!(r.candidate.is_none());
        }
        let oversize = pair(257, 256, &[], None);
        assert_eq!(
            compare_versions(None, Some(&oversize), None)
                .unwrap_err()
                .code(),
            "LIMIT_EXCEEDED"
        );
    }
}
