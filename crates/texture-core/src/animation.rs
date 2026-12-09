use serde_json::{Map, Value};

use crate::{Animation, Frame};

const MAX_FRAMES: usize = 4096;

fn integer(value: &Value, key: &str, zero_allowed: bool) -> Result<u32, String> {
    let min = u64::from(!zero_allowed);
    value
        .as_u64()
        .filter(|n| (min..=i32::MAX as u64).contains(n))
        .map(|n| n as u32)
        .ok_or_else(|| {
            format!(
                "{key} must be a {} integer.",
                if zero_allowed {
                    "non-negative"
                } else {
                    "positive"
                }
            )
        })
}

fn optional_int(object: &Map<String, Value>, key: &str) -> Result<Option<u32>, String> {
    object
        .get(key)
        .map(|value| integer(value, key, false))
        .transpose()
}

pub(crate) fn parse(
    metadata: Option<&[u8]>,
    width: u32,
    height: u32,
) -> Result<Option<Animation>, String> {
    let Some(metadata) = metadata else {
        return Ok(None);
    };
    let root: Value =
        serde_json::from_slice(metadata).map_err(|err| format!("Invalid .png.mcmeta: {err}"))?;
    let root = root
        .as_object()
        .ok_or(".png.mcmeta must contain a JSON object.")?;
    let Some(animation) = root.get("animation") else {
        return Ok(None);
    };
    let obj = animation
        .as_object()
        .ok_or("animation must be a JSON object.")?;
    let (frame_width, frame_height) =
        match (optional_int(obj, "width")?, optional_int(obj, "height")?) {
            (Some(w), Some(h)) => (w, h),
            (Some(w), None) => (w, height),
            (None, Some(h)) => (width, h),
            (None, None) => (width.min(height), width.min(height)),
        };
    if !width.is_multiple_of(frame_width) || !height.is_multiple_of(frame_height) {
        return Err(format!(
            "Frame {frame_width}x{frame_height} does not tile the {width}x{height} PNG sheet."
        ));
    }
    let frame_count = (width / frame_width) * (height / frame_height);
    if frame_count as usize > MAX_FRAMES {
        return Err(format!(
            "This preview supports at most {MAX_FRAMES} source frames."
        ));
    }
    let default_time = optional_int(obj, "frametime")?.unwrap_or(1);
    let interpolate = obj
        .get("interpolate")
        .map(|v| v.as_bool().ok_or("interpolate must be true or false."))
        .transpose()?
        .unwrap_or(false);

    let mut frames = Vec::new();
    if let Some(sequence) = obj.get("frames") {
        let sequence = sequence.as_array().ok_or("frames must be a JSON array.")?;
        if sequence.len() > MAX_FRAMES {
            return Err(format!(
                "This preview supports at most {MAX_FRAMES} playback steps."
            ));
        }
        for (step, entry) in sequence.iter().enumerate() {
            let (index, time) = match entry.as_object() {
                Some(frame) => {
                    let index = integer(
                        frame.get("index").ok_or("Frame object is missing index.")?,
                        "index",
                        true,
                    )?;
                    (index, optional_int(frame, "time")?.unwrap_or(default_time))
                }
                None => (integer(entry, "frames entry", true)?, default_time),
            };
            if index >= frame_count {
                return Err(format!("Playback step {step} points to source frame {index}, but the sheet only has {frame_count} frames."));
            }
            frames.push(Frame { index, time });
        }
    }
    if frames.is_empty() {
        frames.extend((0..frame_count).map(|index| Frame {
            index,
            time: default_time,
        }));
    }
    Ok(Some(Animation {
        frame_width,
        frame_height,
        frames,
        interpolate,
    }))
}
