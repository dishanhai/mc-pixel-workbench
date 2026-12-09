#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod proposal_link;

use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;
use texture_core::{AssetSummary, Diff, Error as CoreError, PixelEdit, Snapshot, Workspace};
use texture_link::{workspace_key, DesktopServer, LinkError, Method, Request};

use proposal_link::{Inbox, Proposal};

const INBOX_EVENT: &str = "mcp-inbox-changed";

#[derive(Serialize)]
struct Failure {
    code: String,
    message: String,
}

impl Failure {
    fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

impl From<CoreError> for Failure {
    fn from(error: CoreError) -> Self {
        Self::new(error.code(), error.to_string())
    }
}

impl From<LinkError> for Failure {
    fn from(error: LinkError) -> Self {
        Self::new(error.code, error.message)
    }
}

struct Session {
    root: PathBuf,
    workspace: Workspace,
    inbox: Option<Inbox>,
}

#[derive(Default)]
struct Desktop {
    session: Option<Session>,
    listening: bool,
    link_error: Option<String>,
}

#[derive(Serialize)]
struct Project {
    name: String,
    assets: Vec<AssetSummary>,
}

#[derive(Serialize)]
struct OpenTexture {
    project: Project,
    snapshot: Snapshot,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct McpState {
    enabled: bool,
    listening: bool,
    seen_cli: bool,
    error: Option<String>,
    proposals: Vec<Proposal>,
}

#[derive(Serialize)]
struct ProposalDetail {
    proposal: Proposal,
    edits: Vec<PixelEdit>,
}

type Store = Mutex<Desktop>;
type Cmd<T> = Result<T, Failure>;

fn canonical(path: PathBuf) -> Cmd<PathBuf> {
    path.canonicalize()
        .map_err(|error| Failure::new("FILE_UNAVAILABLE", error.to_string()))
}

fn path_id(path: &Path) -> Cmd<String> {
    path.to_str()
        .map(|path| path.replace('\\', "/"))
        .ok_or_else(|| Failure::new("INVALID_ASSET", "材质路径不是有效的 Unicode 文本。"))
}

fn project(session: &Session) -> Cmd<Project> {
    Ok(Project {
        name: session
            .root
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "本地工作区".to_owned()),
        assets: session.workspace.list_assets()?,
    })
}

fn session(root: PathBuf) -> Cmd<Session> {
    let workspace = Workspace::new(&root)?;
    Ok(Session {
        root,
        workspace,
        inbox: None,
    })
}

fn state_lock(state: &Store) -> Cmd<std::sync::MutexGuard<'_, Desktop>> {
    state
        .lock()
        .map_err(|_| Failure::new("STATE_UNAVAILABLE", "工作区状态不可用，请重启工坊。"))
}

fn notify(app: &AppHandle) {
    let _ = app.emit(INBOX_EVENT, ());
}

fn with_session<T>(state: &Store, run: impl FnOnce(&mut Session) -> Cmd<T>) -> Cmd<T> {
    let mut state = state_lock(state)?;
    let current = state
        .session
        .as_mut()
        .ok_or_else(|| Failure::new("NO_WORKSPACE", "请先打开工作区。"))?;
    run(current)
}

fn write_snapshot(
    app: &AppHandle,
    state: &Store,
    saved: bool,
    run: impl FnOnce(&mut Workspace) -> texture_core::Result<Snapshot>,
) -> Cmd<Snapshot> {
    let (snapshot, linked) = with_session(state, |session| {
        let snapshot = run(&mut session.workspace)?;
        if let Some(inbox) = session.inbox.as_mut() {
            inbox.observe(&snapshot, saved);
        }
        Ok((snapshot, session.inbox.is_some()))
    })?;
    if linked {
        notify(app);
    }
    Ok(snapshot)
}

#[tauri::command]
async fn pick_workspace(app: AppHandle, state: State<'_, Store>) -> Cmd<Option<Project>> {
    let Some(path) = app
        .dialog()
        .file()
        .set_title("选择 Minecraft 工程或资源包")
        .blocking_pick_folder()
    else {
        return Ok(None);
    };
    let root = canonical(
        path.into_path()
            .map_err(|error| Failure::new("INVALID_DIRECTORY", error.to_string()))?,
    )?;
    let mut state = state_lock(&state)?;
    if let Some(current) = state
        .session
        .as_ref()
        .filter(|current| current.root == root)
    {
        return Ok(Some(project(current)?));
    }
    let candidate = session(root)?;
    let result = project(&candidate)?;
    state.session = Some(candidate);
    state.link_error = None;
    drop(state);
    notify(&app);
    Ok(Some(result))
}

#[tauri::command]
async fn pick_texture(app: AppHandle, state: State<'_, Store>) -> Cmd<Option<OpenTexture>> {
    let Some(path) = app
        .dialog()
        .file()
        .set_title("打开 PNG 材质")
        .add_filter("PNG", &["png"])
        .blocking_pick_file()
    else {
        return Ok(None);
    };
    let path = canonical(
        path.into_path()
            .map_err(|error| Failure::new("INVALID_ASSET", error.to_string()))?,
    )?;
    let mut state = state_lock(&state)?;
    if let Some(current) = state.session.as_mut() {
        if let Ok(relative) = path.strip_prefix(&current.root) {
            let snapshot = current.workspace.open(&path_id(relative)?)?;
            let linked = current.inbox.is_some();
            let result = OpenTexture {
                project: project(current)?,
                snapshot,
            };
            drop(state);
            if linked {
                notify(&app);
            }
            return Ok(Some(result));
        }
    }
    let parent = path
        .parent()
        .ok_or_else(|| Failure::new("INVALID_ASSET", "无法确定 PNG 所在目录。"))?;
    let root = parent
        .ancestors()
        .find(|path| path.file_name().is_some_and(|name| name == "assets"))
        .and_then(Path::parent)
        .unwrap_or(parent);
    let asset_id = path_id(
        path.strip_prefix(root)
            .map_err(|error| Failure::new("INVALID_ASSET", error.to_string()))?,
    )?;
    let mut candidate = session(root.to_path_buf())?;
    let snapshot = candidate.workspace.open(&asset_id)?;
    let result = OpenTexture {
        project: project(&candidate)?,
        snapshot,
    };
    state.session = Some(candidate);
    state.link_error = None;
    drop(state);
    notify(&app);
    Ok(Some(result))
}

#[tauri::command]
async fn close_workspace(app: AppHandle, state: State<'_, Store>) -> Cmd<()> {
    {
        let mut guard = state_lock(&state)?;
        guard.session = None;
        guard.link_error = None;
    }
    notify(&app);
    Ok(())
}

#[tauri::command]
async fn open_texture(app: AppHandle, state: State<'_, Store>, asset_id: String) -> Cmd<Snapshot> {
    write_snapshot(&app, &state, false, |workspace| workspace.open(&asset_id))
}

#[tauri::command]
async fn edit_texture(
    app: AppHandle,
    state: State<'_, Store>,
    asset_id: String,
    expected_revision: u64,
    edits: Vec<PixelEdit>,
) -> Cmd<Snapshot> {
    write_snapshot(&app, &state, false, |workspace| {
        workspace.edit(&asset_id, expected_revision, &edits)
    })
}

#[tauri::command]
async fn undo_texture(
    app: AppHandle,
    state: State<'_, Store>,
    asset_id: String,
    expected_revision: u64,
) -> Cmd<Snapshot> {
    write_snapshot(&app, &state, false, |workspace| {
        workspace.undo(&asset_id, expected_revision)
    })
}

#[tauri::command]
async fn redo_texture(
    app: AppHandle,
    state: State<'_, Store>,
    asset_id: String,
    expected_revision: u64,
) -> Cmd<Snapshot> {
    write_snapshot(&app, &state, false, |workspace| {
        workspace.redo(&asset_id, expected_revision)
    })
}

#[tauri::command]
async fn reload_texture(
    app: AppHandle,
    state: State<'_, Store>,
    asset_id: String,
    expected_revision: u64,
) -> Cmd<Snapshot> {
    write_snapshot(&app, &state, false, |workspace| {
        workspace.reload(&asset_id, expected_revision)
    })
}

#[tauri::command]
async fn save_texture(
    app: AppHandle,
    state: State<'_, Store>,
    asset_id: String,
    expected_revision: u64,
) -> Cmd<Snapshot> {
    write_snapshot(&app, &state, true, |workspace| {
        workspace.save(&asset_id, expected_revision)
    })
}

#[tauri::command]
async fn diff_texture(state: State<'_, Store>, asset_id: String) -> Cmd<Diff> {
    with_session(&state, |session| Ok(session.workspace.diff(&asset_id)?))
}

fn snapshot_mcp(state: &Desktop) -> McpState {
    let inbox = state
        .session
        .as_ref()
        .and_then(|session| session.inbox.as_ref());
    McpState {
        enabled: inbox.is_some(),
        listening: inbox.is_some() && state.listening,
        seen_cli: inbox.is_some_and(Inbox::seen_cli),
        error: state.link_error.clone(),
        proposals: inbox
            .map(|inbox| inbox.entries().to_vec())
            .unwrap_or_default(),
    }
}

#[tauri::command]
async fn mcp_state(state: State<'_, Store>) -> Cmd<McpState> {
    let mut guard = state_lock(&state)?;
    if let Some(session) = guard.session.as_mut() {
        if let Some(inbox) = session.inbox.as_mut() {
            inbox.refresh_pending(&session.workspace);
        }
    }
    Ok(snapshot_mcp(&guard))
}

fn with_link<T>(
    app: &AppHandle,
    announce: bool,
    run: impl FnOnce(&mut Inbox, &mut Workspace) -> Result<T, LinkError>,
) -> Result<T, LinkError> {
    let (result, changed) = {
        use std::sync::TryLockError;
        let state = app.state::<Store>();
        let mut state = state.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => LinkError::new(
                "DESKTOP_BUSY",
                "The workbench is applying an operation. Retry the read or proposal.",
            ),
            TryLockError::Poisoned(_) => {
                LinkError::new("STATE_UNAVAILABLE", "Desktop state is unavailable.")
            }
        })?;
        let session = state.session.as_mut().ok_or_else(link_unavailable)?;
        let inbox = session.inbox.as_mut().ok_or_else(link_unavailable)?;
        let before = inbox.refresh_pending(&session.workspace);
        let result = run(inbox, &mut session.workspace);
        let after = inbox.refresh_pending(&session.workspace);
        (result, before || after)
    };
    if changed || (announce && result.is_ok()) {
        notify(app);
    }
    result
}

fn link_unavailable() -> LinkError {
    LinkError::new(
        "NO_MATCHING_WORKSPACE",
        "Open and enable MCP in the matching desktop workspace.",
    )
}

async fn receive(app: &AppHandle, request: Request) -> Result<Value, LinkError> {
    if matches!(request.method, Method::Audit) {
        let work = with_link(app, false, |inbox, workspace| {
            inbox.prepare_audit(workspace, request)
        })?;
        let (stamp, result) = tauri::async_runtime::spawn_blocking(move || work.run())
            .await
            .map_err(|_| LinkError::new("AUDIT_FAILED", "The desktop audit worker failed."))??;
        return with_link(app, false, |inbox, workspace| {
            inbox.validate_audit(workspace, &stamp)?;
            Ok(result)
        });
    }
    let announce = matches!(request.method, Method::Probe | Method::Propose);
    with_link(app, announce, |inbox, workspace| {
        inbox.dispatch(workspace, request)
    })
}

#[tauri::command]
async fn set_mcp_enabled(app: AppHandle, state: State<'_, Store>, enabled: bool) -> Cmd<McpState> {
    let result = {
        let mut guard = state_lock(&state)?;
        let session = guard
            .session
            .as_ref()
            .ok_or_else(|| Failure::new("NO_WORKSPACE", "请先打开工作区。"))?;
        if enabled == session.inbox.is_some() {
            return Ok(snapshot_mcp(&guard));
        }
        if !enabled {
            if let Some(session) = guard.session.as_mut() {
                session.inbox = None;
            }
            guard.link_error = None;
        } else {
            let inbox = Inbox::new(workspace_key(&session.root)?);
            if !guard.listening {
                let server = DesktopServer::bind()?;
                let handle = app.clone();
                tauri::async_runtime::spawn(async move {
                    let handler = handle.clone();
                    let outcome = server
                        .run(move |request| {
                            let handle = handler.clone();
                            async move { receive(&handle, request).await }
                        })
                        .await;
                    if let Ok(mut guard) = handle.state::<Store>().lock() {
                        guard.listening = false;
                        guard.link_error = outcome.err().map(|error| error.to_string());
                        if let Some(session) = guard.session.as_mut() {
                            session.inbox = None;
                        }
                    }
                    notify(&handle);
                });
                guard.listening = true;
            }
            if let Some(session) = guard.session.as_mut() {
                session.inbox = Some(inbox);
            }
            guard.link_error = None;
        }
        snapshot_mcp(&guard)
    };
    notify(&app);
    Ok(result)
}

fn inbox_error() -> Failure {
    Failure::new("LINK_DISABLED", "当前工作区未启用 MCP 联动。")
}

#[tauri::command]
async fn mcp_proposal(state: State<'_, Store>, proposal_id: String) -> Cmd<ProposalDetail> {
    with_session(&state, |session| {
        let inbox = session.inbox.as_mut().ok_or_else(inbox_error)?;
        inbox.refresh_pending(&session.workspace);
        let (proposal, edits) = inbox.detail(&proposal_id)?;
        Ok(ProposalDetail {
            proposal: proposal.clone(),
            edits: edits.to_vec(),
        })
    })
}

#[tauri::command]
async fn apply_mcp_proposal(
    app: AppHandle,
    state: State<'_, Store>,
    proposal_id: String,
    asset_id: String,
    expected_revision: u64,
) -> Cmd<Snapshot> {
    let result = with_session(&state, |session| {
        let inbox = session.inbox.as_mut().ok_or_else(inbox_error)?;
        Ok(inbox.apply(
            &mut session.workspace,
            &proposal_id,
            &asset_id,
            expected_revision,
        )?)
    });
    notify(&app);
    result
}

#[tauri::command]
async fn reject_mcp_proposal(
    app: AppHandle,
    state: State<'_, Store>,
    proposal_id: String,
) -> Cmd<()> {
    with_session(&state, |session| {
        session
            .inbox
            .as_mut()
            .ok_or_else(inbox_error)?
            .reject(&proposal_id)?;
        Ok(())
    })?;
    notify(&app);
    Ok(())
}

fn main() {
    tauri::Builder::default()
        .manage(Store::default())
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            pick_workspace,
            pick_texture,
            close_workspace,
            open_texture,
            edit_texture,
            undo_texture,
            redo_texture,
            reload_texture,
            save_texture,
            diff_texture,
            mcp_state,
            set_mcp_enabled,
            mcp_proposal,
            apply_mcp_proposal,
            reject_mcp_proposal,
        ])
        .run(tauri::generate_context!())
        .expect("failed to open MC Pixel Workbench");
}
