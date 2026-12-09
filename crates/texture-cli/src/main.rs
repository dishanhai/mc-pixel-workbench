mod mcp;
mod preview;

use std::{env, ffi::OsStr, path::PathBuf, process::ExitCode};

use rmcp::{ServiceExt, transport::stdio};
use texture_core::Workspace;

const USAGE: &str = "Usage: mc-pixel mcp --headless <resource-pack-root> [--allow-save]";

fn options(mut args: impl Iterator<Item = std::ffi::OsString>) -> Result<(PathBuf, bool), String> {
    if args.next().as_deref() != Some(OsStr::new("mcp"))
        || args.next().as_deref() != Some(OsStr::new("--headless"))
    {
        return Err(USAGE.into());
    }
    let root = args
        .next()
        .filter(|value| !value.is_empty() && !value.to_string_lossy().starts_with("--"))
        .map(PathBuf::from)
        .ok_or(USAGE)?;
    let allow_save = match args.next().as_deref() {
        None => false,
        Some(flag) if flag == OsStr::new("--allow-save") && args.next().is_none() => true,
        _ => return Err(USAGE.into()),
    };
    Ok((root, allow_save))
}

#[tokio::main]
async fn main() -> ExitCode {
    if let Err(error) = run().await {
        eprintln!("{error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let (root, allow_save) = options(env::args_os().skip(1))?;
    let workspace = Workspace::new(root).map_err(|error| format!("{}: {error}", error.code()))?;
    let server = mcp::TextureMcp::new(workspace, allow_save)
        .serve(stdio())
        .await?;
    server.waiting().await?;
    Ok(())
}
