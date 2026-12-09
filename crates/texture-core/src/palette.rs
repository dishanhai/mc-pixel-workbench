use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::{png_io, Error, Rect, Result, Snapshot};

pub const MAX_PALETTE_COLORS: usize = 65_536;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PaletteScope {
    /// A physical source frame index, independent of the playback sequence.
    Frame {
        #[serde(rename = "frameIndex")]
        frame_index: u32,
    },
    SourceSheet,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaletteColor {
    pub rgba: String,
    pub count: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaletteSummary {
    pub scope: PaletteScope,
    pub total_pixels: u32,
    pub transparent_pixels: u32,
    pub distinct_visible_colors: u32,
    /// Visible RGBA8 colors, sorted by count descending, then RGBA ascending.
    pub colors: Vec<PaletteColor>,
}

fn region(snapshot: &Snapshot, scope: PaletteScope) -> Result<Rect> {
    let whole = Rect {
        x: 0,
        y: 0,
        width: snapshot.width,
        height: snapshot.height,
    };
    let PaletteScope::Frame { frame_index } = scope else {
        return Ok(whole);
    };
    let invalid_frame =
        || Error::InvalidEdit(format!("Source frame {frame_index} is unavailable."));
    if snapshot.animation_error.is_some() {
        return Err(invalid_frame());
    }
    let Some(animation) = &snapshot.animation else {
        return if frame_index == 0 {
            Ok(whole)
        } else {
            Err(invalid_frame())
        };
    };
    let w = animation.frame_width;
    let h = animation.frame_height;
    if w == 0 || h == 0 || !snapshot.width.is_multiple_of(w) || !snapshot.height.is_multiple_of(h) {
        return Err(invalid_frame());
    }
    let across = snapshot.width / w;
    let down = snapshot.height / h;
    if frame_index >= across * down {
        return Err(invalid_frame());
    }
    Ok(Rect {
        x: (frame_index % across) * w,
        y: (frame_index / across) * h,
        width: w,
        height: h,
    })
}

/// Counts unblended RGBA8 from the snapshot, which may contain unsaved edits.
/// Each texel in the selected source region is counted once, including unused
/// slots in the whole sheet. Invisible RGB is never exposed as a swatch.
pub fn summarize_palette(snapshot: &Snapshot, scope: PaletteScope) -> Result<PaletteSummary> {
    if snapshot.source_bit_depth > 8 {
        return Err(Error::ReadOnly(
            "A 16-bit PNG is shown as an 8-bit preview; exact source colors cannot be counted."
                .into(),
        ));
    }
    if snapshot.rgba.len() != png_io::rgba_len(snapshot.width, snapshot.height)? {
        return Err(Error::InvalidEdit(
            "RGBA buffer length doesn't match texture size.".into(),
        ));
    }
    let region = region(snapshot, scope)?;
    let mut counts: HashMap<u32, u32> = HashMap::new();
    let mut transparent_pixels = 0;
    for y in region.y..region.y + region.height {
        let start = ((y * snapshot.width + region.x) * 4) as usize;
        let end = start + region.width as usize * 4;
        for pixel in snapshot.rgba[start..end].as_chunks::<4>().0 {
            if pixel[3] == 0 {
                transparent_pixels += 1;
                continue;
            }
            *counts.entry(u32::from_be_bytes(*pixel)).or_default() += 1;
            if counts.len() > MAX_PALETTE_COLORS {
                return Err(Error::Limit(format!(
                    "Too many visible colors for a complete palette (maximum {MAX_PALETTE_COLORS}); try a smaller source frame."
                )));
            }
        }
    }
    let mut sorted: Vec<_> = counts.into_iter().collect();
    sorted.sort_unstable_by_key(|&(rgba, count)| (std::cmp::Reverse(count), rgba));
    Ok(PaletteSummary {
        scope,
        total_pixels: region.width * region.height,
        transparent_pixels,
        distinct_visible_colors: sorted.len() as u32,
        colors: sorted
            .into_iter()
            .map(|(rgba, count)| PaletteColor {
                rgba: format!("#{rgba:08X}"),
                count,
            })
            .collect(),
    })
}
