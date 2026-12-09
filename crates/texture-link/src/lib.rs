//! Local-only Windows transport between the MCP stdio adapter and the desktop authority.
//! The transport exposes no operation that can apply, undo or save a proposal.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{fmt, future::Future, path::Path};

pub mod palette_view;

#[cfg(windows)]
mod win;

pub const WIRE_VERSION: u16 = 1;
pub const MAX_REQUEST_BYTES: usize = 64 * 1024;
pub const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

pub type Result<T> = std::result::Result<T, LinkError>;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkError {
    pub code: String,
    pub message: String,
}

impl LinkError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }

    #[cfg(not(windows))]
    fn unsupported() -> Self {
        Self::new(
            "UNSUPPORTED_PLATFORM",
            "The desktop MCP link is only available on Windows.",
        )
    }
}

impl fmt::Display for LinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for LinkError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Method {
    Probe,
    List,
    Inspect,
    Audit,
    Propose,
    ProposalStatus,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    pub workspace_key: String,
    pub method: Method,
    pub params: Value,
}

impl Request {
    /// Call while holding the GUI session lock, before looking up any asset.
    /// None means the GUI has no shared workspace or link access was disabled.
    pub fn require_workspace(&self, active: Option<&str>) -> Result<()> {
        if active == Some(self.workspace_key.as_str()) {
            Ok(())
        } else {
            Err(LinkError::new(
                "NO_MATCHING_WORKSPACE",
                "The desktop has not enabled access to this workspace.",
            ))
        }
    }
}

/// Computes a workspace fingerprint without exposing the resolved path on the wire.
pub fn workspace_key(root: &Path) -> Result<String> {
    #[cfg(windows)]
    {
        win::workspace_key(root)
    }
    #[cfg(not(windows))]
    {
        let _ = root;
        Err(LinkError::unsupported())
    }
}

/// Sends one request over an independently authenticated local connection.
pub async fn request(root: &Path, method: Method, params: Value) -> Result<Value> {
    let key = workspace_key(root)?;
    request_key(&key, method, params).await
}

pub async fn request_key(workspace_key: &str, method: Method, params: Value) -> Result<Value> {
    #[cfg(windows)]
    {
        win::request(workspace_key, method, params).await
    }
    #[cfg(not(windows))]
    {
        let _ = (workspace_key, method, params);
        Err(LinkError::unsupported())
    }
}

/// One current-user listener. Dropping or cancelling it closes the pipe.
pub struct DesktopServer {
    #[cfg(windows)]
    pipe: tokio::net::windows::named_pipe::NamedPipeServer,
}

impl DesktopServer {
    /// Call inside the application's I/O runtime; success means the listener is actually bound.
    pub fn bind() -> Result<Self> {
        #[cfg(windows)]
        {
            win::bind()
        }
        #[cfg(not(windows))]
        {
            Err(LinkError::unsupported())
        }
    }

    /// The handler must yield rather than block indefinitely, and validate the workspace
    /// against the active GUI session. Transport cancellation is not a proposal transaction.
    pub async fn run<H, F>(self, handler: H) -> Result<()>
    where
        H: Fn(Request) -> F + Send + Sync,
        F: Future<Output = Result<Value>> + Send,
    {
        #[cfg(windows)]
        {
            win::run(self.pipe, handler).await
        }
        #[cfg(not(windows))]
        {
            let _ = (self, handler);
            Err(LinkError::unsupported())
        }
    }
}

pub async fn serve<H, F>(handler: H) -> Result<()>
where
    H: Fn(Request) -> F + Send + Sync,
    F: Future<Output = Result<Value>> + Send,
{
    DesktopServer::bind()?.run(handler).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_mismatched_or_unshared_workspace() {
        let request = Request {
            workspace_key: "a".repeat(64),
            method: Method::Probe,
            params: serde_json::json!({}),
        };
        assert!(request
            .require_workspace(Some(&request.workspace_key))
            .is_ok());
        assert_eq!(
            request.require_workspace(Some("other")).unwrap_err().code,
            "NO_MATCHING_WORKSPACE"
        );
        assert_eq!(
            request.require_workspace(None).unwrap_err().code,
            "NO_MATCHING_WORKSPACE"
        );
    }

    #[test]
    fn method_has_no_mutation_commands() {
        for cmd in ["apply", "undo", "save", "write", "commit", "draft"] {
            assert!(serde_json::from_value::<Method>(Value::String(cmd.into())).is_err());
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn unsupported_platform_never_binds_a_listener() {
        let Err(err) = DesktopServer::bind() else {
            panic!("unexpected server")
        };
        assert_eq!(err.code, "UNSUPPORTED_PLATFORM");
        assert_eq!(
            workspace_key(Path::new(".")).unwrap_err().code,
            "UNSUPPORTED_PLATFORM"
        );
    }
}
