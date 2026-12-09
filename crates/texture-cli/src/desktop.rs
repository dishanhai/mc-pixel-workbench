//! Stdio-facing adapter for the existing Workbench writer. No local Workspace is opened here.

use base64::{Engine, engine::general_purpose::STANDARD};
use rmcp::model::ContentBlock;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;
use texture_link::{LinkError, Method, request_key, workspace_key};
use tokio::sync::Mutex;

use crate::{
    mcp::{Response, ToolError, ToolResult},
    preview::IMAGE_EDGE,
};

pub(crate) const MAX_EDITS: usize = 512;
const MAX_PREVIEW_BYTES: usize = 48 * 1024;

pub(crate) struct Desktop {
    key: String,
    session: String,
    in_flight: Mutex<()>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Payload {
    data: Value,
    #[serde(default)]
    images: Vec<String>,
}

impl Desktop {
    pub(crate) async fn connect(root: &Path) -> ToolResult<Self> {
        let key = workspace_key(root).map_err(|error| public_error(error, &[]))?;
        let value = request_key(&key, Method::Probe, json!({}))
            .await
            .map_err(|error| public_error(error, &[&key]))?;
        let info = payload(value)?;
        let session = info.data["workspaceSession"].as_str().filter(|session| {
            !session.is_empty()
                && session.len() <= 128
                && session
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        });
        let session = session
            .filter(|_| info.data["mode"] == "desktop" && info.images.is_empty())
            .ok_or_else(|| bad_response("Workbench did not provide a valid desktop session."))?;
        Ok(Self {
            key,
            session: session.to_owned(),
            in_flight: Mutex::new(()),
        })
    }

    pub(crate) async fn request(
        &self,
        method: Method,
        args: impl Serialize,
    ) -> ToolResult<Response> {
        let _guard = self.in_flight.try_lock().map_err(|_| {
            ToolError::new("DESKTOP_BUSY", "A desktop request is already in flight. Inspect its result before sending another.")
        })?;
        let mut args = serde_json::to_value(args).map_err(|_| {
            ToolError::new("INVALID_ARGUMENTS", "Could not encode desktop arguments.")
        })?;
        let object = args.as_object_mut().ok_or_else(|| {
            ToolError::new(
                "INVALID_ARGUMENTS",
                "Expected desktop arguments to be an object.",
            )
        })?;
        object.insert("workspaceSession".into(), json!(self.session));
        let private = [self.key.as_str(), self.session.as_str()];
        let reply = request_key(&self.key, method, args)
            .await
            .map_err(|error| public_error(error, &private))?;
        let Payload { data, images } = payload(reply)?;
        if !public_data(&data, &private) {
            return Err(bad_response(
                "Workbench returned private connection or filesystem information.",
            ));
        }
        let images = images
            .into_iter()
            .map(image)
            .collect::<ToolResult<Vec<_>>>()?;
        Ok((data, images))
    }
}

fn payload(reply: Value) -> ToolResult<Payload> {
    let payload = serde_json::from_value::<Payload>(reply)
        .map_err(|_| bad_response("Workbench returned an incompatible tool result."))?;
    if !payload.data.is_object() || payload.images.len() > 2 {
        return Err(bad_response(
            "Expected structured results and at most two preview images.",
        ));
    }
    Ok(payload)
}

fn image(encoded: String) -> ToolResult<ContentBlock> {
    if encoded.len() > 4 * MAX_PREVIEW_BYTES.div_ceil(3) {
        return Err(bad_response("Workbench preview exceeds the size limit."));
    }
    let png = STANDARD
        .decode(&encoded)
        .map_err(|_| bad_response("Invalid preview encoding."))?;
    if png.len() < 24
        || png.len() > MAX_PREVIEW_BYTES
        || !png.starts_with(b"\x89PNG\r\n\x1a\n")
        || &png[12..16] != b"IHDR"
    {
        return Err(bad_response("Expected a bounded PNG preview."));
    }
    let width = u32::from_be_bytes(png[16..20].try_into().expect("checked PNG header"));
    let height = u32::from_be_bytes(png[20..24].try_into().expect("checked PNG header"));
    if !(1..=IMAGE_EDGE).contains(&width) || !(1..=IMAGE_EDGE).contains(&height) {
        return Err(bad_response(
            "Workbench preview exceeds the pixel dimensions limit.",
        ));
    }
    Ok(ContentBlock::image(encoded, "image/png"))
}

fn path_like(text: &str) -> bool {
    let trimmed = text.trim_start();
    trimmed.starts_with(['/', '\\'])
        || text.contains("file://")
        || text.contains("\\\\")
        || text.as_bytes().windows(3).any(|bytes| {
            bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && matches!(bytes[2], b'/' | b'\\')
        })
}

fn public_text(text: &str, private: &[&str]) -> bool {
    !path_like(text) && !private.iter().any(|part| text.contains(part))
}

fn public_data(value: &Value, private: &[&str]) -> bool {
    match value {
        Value::String(text) => public_text(text, private),
        Value::Array(values) => values.iter().all(|value| public_data(value, private)),
        Value::Object(fields) => fields.iter().all(|(key, value)| {
            !matches!(key.as_str(), "workspaceSession" | "workspaceKey")
                && public_text(key, private)
                && public_data(value, private)
        }),
        _ => true,
    }
}

fn public_error(error: LinkError, private: &[&str]) -> ToolError {
    let code_ok = !error.code.is_empty()
        && error.code.len() <= 64
        && public_text(&error.code, private)
        && error
            .code
            .bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_');
    let code = if code_ok {
        error.code
    } else {
        "DESKTOP_LINK_ERROR".into()
    };
    let message = if error.message.len() <= 2048 && public_text(&error.message, private) {
        error.message
    } else {
        "Desktop request failed. See the Workbench for details.".into()
    };
    ToolError::new(code, message)
}

fn bad_response(message: &str) -> ToolError {
    ToolError::new("INVALID_DESKTOP_RESPONSE", message)
}
