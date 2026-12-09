mod desktop;
mod mcp;
mod preview;

use std::{env, ffi::OsStr, path::PathBuf, process::ExitCode};

use rmcp::{ServiceExt, transport::stdio};
use texture_core::Workspace;

const USAGE: &str = "Usage: mc-pixel mcp --desktop <workspace-root>\n       mc-pixel mcp --headless <workspace-root> [--allow-save]";

enum Launch {
    Desktop(PathBuf),
    Headless { root: PathBuf, allow_save: bool },
}

fn options(mut args: impl Iterator<Item = std::ffi::OsString>) -> Result<Launch, String> {
    if args.next().as_deref() != Some(OsStr::new("mcp")) {
        return Err(USAGE.into());
    }
    let mode = args.next().ok_or(USAGE)?;
    let root = args
        .next()
        .filter(|value| !value.is_empty() && !value.to_string_lossy().starts_with("--"))
        .map(PathBuf::from)
        .ok_or(USAGE)?;
    if mode == "--desktop" {
        if args.next().is_some() {
            return Err(
                "Desktop mode does not accept write flags. Apply and save in the Workbench.".into(),
            );
        }
        return Ok(Launch::Desktop(root));
    }
    if mode != "--headless" {
        return Err(USAGE.into());
    }
    let allow_save = match args.next().as_deref() {
        None => false,
        Some(flag) if flag == OsStr::new("--allow-save") && args.next().is_none() => true,
        _ => return Err(USAGE.into()),
    };
    Ok(Launch::Headless { root, allow_save })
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
    let app = match options(env::args_os().skip(1))? {
        Launch::Desktop(root) => mcp::TextureMcp::connect(&root).await?,
        Launch::Headless { root, allow_save } => {
            let workspace =
                Workspace::new(root).map_err(|error| format!("{}: {error}", error.code()))?;
            mcp::TextureMcp::new(workspace, allow_save)
        }
    };
    let server = app.serve(stdio()).await?;
    server.waiting().await?;
    Ok(())
}
