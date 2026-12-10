use std::{
    collections::{hash_map::DefaultHasher, HashMap, HashSet},
    hash::{Hash, Hasher},
};

use serde_json::json;

use crate::{Finding, FindingAsset, Rect, Result, Snapshot, Workspace};

fn full(sheet: &Snapshot) -> Rect {
    Rect {
        x: 0,
        y: 0,
        width: sheet.width,
        height: sheet.height,
    }
}

fn location(sheet: &Snapshot, edit: bool, source_frame: Option<u32>, roi: Rect) -> FindingAsset {
    FindingAsset {
        asset_id: sheet.asset_id.clone(),
        revision: edit.then_some(sheet.revision),
        source_frame,
        roi: Some(roi),
    }
}

pub fn audit_snapshot(sheet: &Snapshot) -> Vec<Finding> {
    inspect(sheet, true)
}

fn inspect(sheet: &Snapshot, opened: bool) -> Vec<Finding> {
    inspect_frame(sheet, opened, None)
}

pub(crate) fn inspect_frame(sheet: &Snapshot, opened: bool, frame: Option<u32>) -> Vec<Finding> {
    if let Some(error) = &sheet.animation_error {
        return vec![Finding {
            rule_id: "animation.invalid".into(),
            severity: "error".into(),
            certainty: "confirmed".into(),
            message: error.clone(),
            assets: vec![location(sheet, opened, None, full(sheet))],
            evidence: json!({"sidecar": format!("{}.mcmeta", sheet.asset_id)}),
        }];
    }
    let (w, h) = sheet
        .animation
        .as_ref()
        .map(|a| (a.frame_width, a.frame_height))
        .unwrap_or((sheet.width, sheet.height));
    let mut findings = Vec::new();
    let applies_to_atlas = sheet
        .asset_id
        .split('/')
        .collect::<Vec<_>>()
        .windows(2)
        .any(|dirs| dirs[0] == "textures" && matches!(dirs[1], "block" | "item"));
    if applies_to_atlas && (!w.is_power_of_two() || !h.is_power_of_two()) {
        findings.push(Finding {
            rule_id: "grid.non_power_of_two".into(),
            severity: "notice".into(),
            certainty: "confirmed".into(),
            message: "Block/item frame size isn't a power of two. Check the intended texel density and mipmap settings; this isn't necessarily an error.".into(),
            assets: vec![location(sheet, opened, Some(frame.unwrap_or(0)), Rect { x: frame.map_or(0, |i| i % (sheet.width / w) * w), y: frame.map_or(0, |i| i / (sheet.width / w) * h), width: w, height: h })],
            evidence: json!({"frameWidth": w, "frameHeight": h}),
        });
    }
    if sheet.width == 0
        || sheet.height == 0
        || w == 0
        || h == 0
        || u64::from(sheet.width) * u64::from(sheet.height) != sheet.rgba.len() as u64 / 4
        || !(16..=256).contains(&w)
        || !(16..=256).contains(&h)
        || w % 2 != 0
        || h % 2 != 0
    {
        return findings;
    }
    let cols = sheet.width / w;
    let rows = sheet.height / h;
    for index in frame.map_or(0..cols * rows, |i| i..i + 1) {
        let frame = Rect {
            x: (index % cols) * w,
            y: (index / cols) * h,
            width: w,
            height: h,
        };
        if let Some((mismatch, uniform, divergent)) = grid_sample(sheet, frame) {
            findings.push(Finding {
                rule_id: "grid.suspect_mixed_2x".into(),
                severity: "notice".into(),
                certainty: "heuristic".into(),
                message: "Most nonempty areas align to a 2×2 texel grid, but this patch doesn't. Check if the extra detail is intentional.".into(),
                assets: vec![location(sheet, opened, Some(index), mismatch)],
                evidence: json!({"gridSize":2, "uniformVisibleTiles":uniform, "differentVisibleTiles":divergent}),
            });
            // One actionable example per texture; animation steps may deliberately repeat the same detail.
            break;
        }
    }
    findings
}

fn grid_sample(sheet: &Snapshot, frame: Rect) -> Option<(Rect, u32, u32)> {
    let mut aligned = 0;
    let mut off_grid = 0;
    let mut first = None;
    let mut palette = HashSet::new();
    for y in (frame.y..frame.y + frame.height).step_by(2) {
        for x in (frame.x..frame.x + frame.width).step_by(2) {
            let idx = ((y * sheet.width + x) * 4) as usize;
            let below = idx + sheet.width as usize * 4;
            let tile = [
                visible(&sheet.rgba[idx..idx + 4]),
                visible(&sheet.rgba[idx + 4..idx + 8]),
                visible(&sheet.rgba[below..below + 4]),
                visible(&sheet.rgba[below + 4..below + 8]),
            ];
            if tile.iter().any(|p| (1..255).contains(&p[3])) {
                // Glass, fade and emissive gradients have legitimate sub-grid shading.
                return None;
            }
            if tile.iter().all(|p| p[3] == 0) {
                continue;
            }
            if tile.iter().all(|p| p == &tile[0]) {
                aligned += 1;
                palette.insert(tile[0]);
            } else {
                off_grid += 1;
                first.get_or_insert(Rect {
                    x,
                    y,
                    width: 2,
                    height: 2,
                });
            }
        }
    }
    first
        .filter(|_| aligned >= 16 && palette.len() >= 4 && aligned >= off_grid * 9)
        .map(|roi| (roi, aligned, off_grid))
}

fn visible(pixel: &[u8]) -> [u8; 4] {
    if pixel[3] == 0 {
        [0; 4]
    } else {
        pixel.try_into().expect("one RGBA texel")
    }
}

pub(crate) fn health_duplicate(
    sheet: &Snapshot,
    bytes: &[u8],
    sheet_opened: bool,
    other: &Snapshot,
    other_bytes: &[u8],
    other_opened: bool,
) -> Option<Finding> {
    if (sheet.width, sheet.height) != (other.width, other.height)
        || !sheet
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .zip(other.rgba.as_chunks::<4>().0)
            .all(|(a, b)| visible(a) == visible(b))
    {
        return None;
    }
    let exact = (!bytes.is_empty() && !other_bytes.is_empty()).then(|| bytes == other_bytes);
    let timing = if sheet.animation_error.is_some() || other.animation_error.is_some() {
        None
    } else {
        Some(sheet.animation == other.animation)
    };
    Some(Finding {
        rule_id: if exact == Some(true) { "duplicate.png_bytes" } else { "duplicate.visible_texels" }.into(),
        severity: "notice".into(),
        certainty: "confirmed".into(),
        message: "Same visible texels. PNG bytes and known timing are independent; this does not establish equivalent metadata, usage, or safe replacement.".into(),
        assets: vec![location(sheet, sheet_opened, None, full(sheet)), location(other, other_opened, None, full(other))],
        evidence: json!({
            "samePngBytes": exact, "sameRGBA": sheet.rgba == other.rgba,
            "sameKnownAnimationTiming": timing, "ignoredRgbWhereAlphaIsZero": true,
        }),
    })
}

fn fingerprint(sheet: &Snapshot) -> (u32, u32, u64) {
    let mut hash = DefaultHasher::new();
    for pixel in sheet.rgba.as_chunks::<4>().0 {
        visible(pixel).hash(&mut hash);
    }
    (sheet.width, sheet.height, hash.finish())
}

pub(crate) fn workspace(workspace: &Workspace, requested: Option<&str>) -> Result<Vec<Finding>> {
    let mut findings = Vec::new();
    let mut groups: HashMap<_, Vec<String>> = HashMap::new();
    if let Some(id) = requested {
        let (snapshot, _, opened) = workspace.audit_input(id)?;
        findings.extend(inspect(&snapshot, opened));
        if !snapshot.writable {
            return Ok(findings);
        }
        groups.insert(fingerprint(&snapshot), vec![id.to_owned()]);
    }

    let mut duplicate_total = 0usize;
    for entry in workspace.list_assets()? {
        let id = entry.asset_id.as_str();
        if requested == Some(id) {
            continue;
        }
        let (sheet, bytes, opened) = match workspace.audit_input(id) {
            Ok(input) => input,
            Err(err) => {
                if requested.is_none() {
                    findings.push(Finding {
                        rule_id: "source.unavailable".into(),
                        severity: "warning".into(),
                        certainty: "confirmed".into(),
                        message: err.to_string(),
                        assets: vec![FindingAsset {
                            asset_id: id.to_owned(),
                            revision: None,
                            source_frame: None,
                            roi: None,
                        }],
                        evidence: json!({"code": err.code()}),
                    });
                }
                continue;
            }
        };
        if requested.is_none() {
            findings.extend(inspect(&sheet, opened));
        }
        // Some read-only sources were quantized for preview. Don't infer equality from that view.
        if !sheet.writable {
            continue;
        }
        let key = fingerprint(&sheet);
        let group = if let Some(existing) = groups.get_mut(&key) {
            existing
        } else if requested.is_some() {
            continue;
        } else {
            groups.entry(key).or_default()
        };
        let mut found = false;
        for representative in group.iter() {
            let Ok((other, other_bytes, other_opened)) = workspace.audit_input(representative)
            else {
                continue;
            };
            let visible_equal = sheet
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .zip(other.rgba.as_chunks::<4>().0)
                .all(|(a, b)| visible(a) == visible(b));
            if !visible_equal {
                continue;
            }
            found = true;
            duplicate_total += 1;
            if duplicate_total <= 100 {
                let exact_bytes =
                    (!bytes.is_empty() && !other_bytes.is_empty()).then(|| bytes == other_bytes);
                let rgba_equal = sheet.rgba == other.rgba;
                let same_timing =
                    if sheet.animation_error.is_some() || other.animation_error.is_some() {
                        None
                    } else {
                        Some(sheet.animation == other.animation)
                    };
                findings.push(Finding {
                    rule_id: if exact_bytes == Some(true) { "duplicate.png_bytes" } else { "duplicate.visible_texels" }.into(),
                    severity: "notice".into(),
                    certainty: "confirmed".into(),
                    message: "Same visible texels. Review the asset references and animation before considering reuse; neither asset was changed.".into(),
                    assets: vec![
                        location(&other, other_opened, None, full(&other)),
                        location(&sheet, opened, None, full(&sheet)),
                    ],
                    evidence: json!({
                        "samePngBytes":exact_bytes, "sameRGBA":rgba_equal,
                        "sameKnownAnimationTiming":same_timing,
                        "ignoredRgbWhereAlphaIsZero":true,
                    }),
                });
            }
            break;
        }
        if !found && requested.is_none() {
            group.push(id.to_owned());
        }
    }
    if duplicate_total > 100 {
        findings.push(Finding {
            rule_id: "audit.duplicates_truncated".into(),
            severity: "notice".into(),
            certainty: "confirmed".into(),
            message: "Only the first 100 duplicate comparisons are shown; audit a single texture for a narrower result.".into(),
            assets: Vec::new(),
            evidence: json!({"duplicateComparisons":duplicate_total}),
        });
    }
    Ok(findings)
}
