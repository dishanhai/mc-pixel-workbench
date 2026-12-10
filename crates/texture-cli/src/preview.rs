use base64::{Engine, engine::general_purpose::STANDARD};
use rmcp::model::ContentBlock;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use texture_core::{Rect, Snapshot, png_region};

use crate::mcp::{ToolError, ToolResult};

pub(crate) const IMAGE_EDGE: u32 = 96;
pub(crate) const MAX_PIXELS_IN_EVIDENCE: usize = 16;

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Region {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

pub(crate) fn metadata(snapshot: &Snapshot) -> Value {
    let animation = snapshot.animation.as_ref().map(|animation| {
        json!({
            "frameWidth": animation.frame_width, "frameHeight": animation.frame_height,
            "stepCount": animation.frames.len(),
            "frames": &animation.frames[..animation.frames.len().min(128)],
            "framesTruncated": animation.frames.len() > 128,
            "interpolate": animation.interpolate,
        })
    });
    json!({
        "assetId": snapshot.asset_id,
        "revision": snapshot.revision,
        "width": snapshot.width, "height": snapshot.height,
        "writable": snapshot.writable, "alphaWritable": snapshot.alpha_writable,
        "readOnlyReason": snapshot.read_only_reason, "dirty": snapshot.dirty,
        "animation": animation,
        "animationError": snapshot.animation_error,
    })
}

pub(crate) struct Difference {
    pub json: Value,
    pub bounds_origin: Option<(u32, u32)>,
    pub count: u64,
}

pub(crate) fn difference(before: &Snapshot, after: &Snapshot) -> Difference {
    let mut count = 0_u64;
    let mut visible = 0_u64;
    let mut min_x = before.width;
    let mut min_y = before.height;
    let mut max_x = 0;
    let mut max_y = 0;
    let mut pixels = Vec::new();
    for (index, (old, new)) in before
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(after.rgba.as_chunks::<4>().0)
        .enumerate()
    {
        if old == new {
            continue;
        }
        let x = ((index as u64) % u64::from(before.width)) as u32;
        let y = ((index as u64) / u64::from(before.width)) as u32;
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
        count += 1;
        let visible_change = old[3] != 0 || new[3] != 0;
        visible += u64::from(visible_change);
        if pixels.len() < MAX_PIXELS_IN_EVIDENCE {
            pixels.push(
                json!({"x": x, "y": y, "before": old, "after": new, "visible": visible_change}),
            );
        }
    }
    Difference {
        json: json!({
            "changedPixels": count,
            "visibleChangedPixels": visible,
            "bounds": (count > 0).then(|| json!({
                "x": min_x, "y": min_y, "width": max_x - min_x + 1, "height": max_y - min_y + 1,
            })),
            "pixels": pixels,
            "pixelsTruncated": count > MAX_PIXELS_IN_EVIDENCE as u64,
            "timelineChanged": false,
        }),
        bounds_origin: (count > 0).then_some((min_x, min_y)),
        count,
    }
}

pub(crate) fn crop(
    snapshot: &Snapshot,
    requested: Option<Region>,
    origin: Option<(u32, u32)>,
) -> ToolResult<Rect> {
    let field = if let Some(region) = requested {
        let valid = region.width > 0
            && region.height > 0
            && region.width <= IMAGE_EDGE
            && region.height <= IMAGE_EDGE
            && region
                .x
                .checked_add(region.width)
                .is_some_and(|right| right <= snapshot.width)
            && region
                .y
                .checked_add(region.height)
                .is_some_and(|bottom| bottom <= snapshot.height);
        if !valid {
            return Err(ToolError::new(
                "INVALID_REGION",
                "Select a non-empty region inside the source PNG, up to 96 × 96 source pixels.",
            ));
        }
        Rect {
            x: region.x,
            y: region.y,
            width: region.width,
            height: region.height,
        }
    } else {
        let (x, y) = origin.unwrap_or((0, 0));
        Rect {
            x,
            y,
            width: (snapshot.width - x).min(IMAGE_EDGE),
            height: (snapshot.height - y).min(IMAGE_EDGE),
        }
    };
    Ok(field)
}

pub(crate) fn image(snapshot: &Snapshot, region: Rect) -> ToolResult<ContentBlock> {
    let data = png_region(snapshot, region)?;
    if data.len() > 48 * 1024 {
        return Err(ToolError::new(
            "PREVIEW_TOO_LARGE",
            "Request a smaller region.",
        ));
    }
    Ok(ContentBlock::image(STANDARD.encode(data), "image/png"))
}
