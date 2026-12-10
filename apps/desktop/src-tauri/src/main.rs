#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod proposal_link;

use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
};

use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;
use texture_core::{
    import_texture_files, publish_new_png, summarize_palette, AssetSummary, Diff, Error as CoreError, PaletteAction, PaletteCommit,
    PaletteScope, PaletteSnapshot, PaletteStore, PaletteSummary, PixelEdit, Snapshot,
    TimelineAction, Workspace, ConnectedPattern, ConnectedPreview,
    HealthAction, HealthDraft, HealthReceipt, HealthRequest, HealthRun,
};
use texture_link::{workspace_key, DesktopServer, LinkError, Method, Request};

mod version_compare;
use proposal_link::{Activity, Inbox, Proposal};

const INBOX_EVENT: &str = "mcp-inbox-changed";
const PALETTE_PAGE_SIZE: usize = 64;

fn health_session(session: Option<&Session>, session_id: u64) -> Cmd<Option<&Workspace>> {
    match session {
        Some(session) => {
            require_session(session, session_id)?;
            Ok(Some(&session.workspace))
        }
        None if session_id == 0 => Ok(None),
        None => Err(Failure::new("STALE_SESSION", "The workspace was closed.")),
    }
}

#[tauri::command]
async fn health_start(state: State<'_, Store>, session_id: u64, request: HealthRequest) -> Cmd<HealthReceipt> {
    let mut state = state_lock(&state)?;
    let workspace = health_session(state.session.as_ref(), session_id)?;
    let id = NEXT_HEALTH_ID.fetch_add(1, Ordering::Relaxed);
    let run = HealthRun::start(id, request, workspace)?;
    let receipt = run.receipt();
    state.health = Some((id, run));
    Ok(receipt)
}

fn with_health<T>(state: &Store, session_id: u64, run_id: u64,
    run: impl FnOnce(&mut HealthRun, Option<&Workspace>) -> Cmd<T>) -> Cmd<T> {
    let mut state = state_lock(state)?;
    let Desktop { session, health, .. } = &mut *state;
    let workspace = health_session(session.as_ref(), session_id)?;
    let (_, active) = health.as_mut().filter(|(id, _)| *id == run_id)
        .ok_or_else(|| Failure::new("STALE_HEALTH_RUN", "The material health run was replaced or closed."))?;
    run(active, workspace)
}

#[tauri::command]
async fn health_step(state: State<'_, Store>, session_id: u64, run_id: u64) -> Cmd<HealthReceipt> {
    with_health(&state, session_id, run_id, |active, ws| Ok(active.step(ws)))
}

#[tauri::command]
async fn health_control(state: State<'_, Store>, session_id: u64, run_id: u64,
    action: HealthAction, draft: Option<HealthDraft>, expected_revision: Option<u64>) -> Cmd<HealthReceipt> {
    with_health(&state, session_id, run_id, |active, ws| Ok(active.control(ws, action, draft, expected_revision)?))
}

#[tauri::command]
async fn connected_preview(
    state: State<'_, Store>, session_id: u64, asset_id: String,
    expected_revision: u64, pattern: ConnectedPattern,
) -> Cmd<ConnectedPreview> {
    with_session(&state, |session| {
        require_session(session, session_id)?;
        Ok(session.workspace.connected_preview(&asset_id, expected_revision, pattern)?)
    })
}
static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_HEALTH_ID: AtomicU64 = AtomicU64::new(1);

static NEXT_COMPARISON_ID: AtomicU64 = AtomicU64::new(1);

fn version_root(state: &Store, session_id: u64) -> Cmd<Option<PathBuf>> {
    let state = state_lock(state)?;
    health_session(state.session.as_ref(), session_id)?;
    Ok(state.session.as_ref().map(|s| s.root.clone()))
}

#[tauri::command]
async fn version_refs(state: State<'_, Store>, session_id: u64) -> Cmd<Vec<String>> {
    let Some(root) = version_root(&state, session_id)? else { return Ok(Vec::new()); };
    let refs = version_compare::refs(&root)?;
    version_root(&state, session_id)?;
    Ok(refs)
}

#[tauri::command]
async fn version_compare(state: State<'_, Store>, session_id: u64, ours: String, theirs: String, asset_id: String) -> Cmd<version_compare::Review> {
    let root = version_root(&state, session_id)?.ok_or_else(|| Failure::new("NO_WORKSPACE", "Open a workspace first."))?;
    let args = version_compare::Request { ours, theirs, asset_id };
    let mut review = version_compare::compare(&root, &args)?;
    let mut state = state_lock(&state)?;
    health_session(state.session.as_ref(), session_id)?;
    state.version = if review.comparison.candidate().is_some() {
        let id = NEXT_COMPARISON_ID.fetch_add(1, Ordering::Relaxed).to_string();
        review.comparison_id = Some(id.clone());
        Some(version_compare::Pending { id, session_id, args, refs: review.refs.clone() })
    } else {
        None
    };
    Ok(review)
}

#[tauri::command]
async fn version_compare_copies(app: AppHandle, state: State<'_, Store>, session_id: u64) -> Cmd<Option<version_compare::Review>> {
    version_root(&state, session_id)?;
    let pick = |title: &str| app.dialog().file().set_title(title).add_filter("PNG", &["png"]).blocking_pick_file().map(dialog_path).transpose();
    let Some(a) = pick("选择左侧 PNG")? else { return Ok(None); };
    let Some(b) = pick("选择右侧 PNG")? else { return Ok(None); };
    let review = version_compare::copies(&a, &b)?;
    let mut state = state_lock(&state)?;
    health_session(state.session.as_ref(), session_id)?;
    state.version = None;
    Ok(Some(review))
}

#[tauri::command]
async fn version_save_candidate(app: AppHandle, state: State<'_, Store>, session_id: u64, comparison_id: String) -> Cmd<Option<String>> {
    let root = version_root(&state, session_id)?.ok_or_else(|| Failure::new("NO_WORKSPACE", "Open a workspace first."))?;
    let pending = {
        let guard = state_lock(&state)?;
        guard.version.as_ref().filter(|p| p.id == comparison_id && p.session_id == session_id).cloned()
            .ok_or_else(|| Failure::new("STALE_COMPARISON", "Compare the refs again."))?
    };
    let name = pending.args.asset_id.rsplit('/').next().unwrap_or("candidate.png");
    let Some(target) = app.dialog().file().set_title("另存合并候选").add_filter("PNG", &["png"]).set_file_name(name).blocking_save_file() else {
        return Ok(None);
    };
    let path = dialog_path(target)?;
    let path = version_compare::outside_repo(&root, &path)?;
    let reviewed = version_compare::compare(&root, &pending.args)?;
    let candidate = reviewed.comparison.candidate().filter(|_| reviewed.refs == pending.refs)
        .ok_or_else(|| Failure::new("STALE_COMPARISON", "Git refs moved or the candidate is unavailable. Compare again."))?;
    let guard = state_lock(&state)?;
    health_session(guard.session.as_ref(), session_id)?;
    if !guard.version.as_ref().is_some_and(|p| p.id == comparison_id && p.session_id == session_id) {
        return Err(Failure::new("STALE_COMPARISON", "The comparison is no longer current."));
    }
    texture_core::publish_version_pair(&path, candidate)?;
    Ok(path.file_name().map(|n| n.to_string_lossy().into_owned()))
}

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
    id: u64,
    root: PathBuf,
    workspace: Workspace,
    inbox: Option<Inbox>,
    project_palette: bool,
}

#[derive(Default)]
struct Desktop {
    session: Option<Session>,
    health: Option<(u64, HealthRun)>,
    version: Option<version_compare::Pending>,
    listening: bool,
    link_error: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Project {
    name: String,
    assets: Vec<AssetSummary>,
    session_id: u64,
    project_palette: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EditorTexture {
    snapshot: Snapshot,
    external_change: bool,
}

#[derive(Serialize)]
struct OpenTexture {
    project: Project,
    #[serde(flatten)]
    texture: EditorTexture,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct McpState {
    enabled: bool,
    listening: bool,
    seen_cli: bool,
    error: Option<String>,
    proposals: Vec<Proposal>,
    activity: Vec<Activity>,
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
        assets: session.workspace.editor_assets()?,
        session_id: session.id,
        project_palette: session.project_palette,
    })
}

fn session(root: PathBuf, project_palette: bool) -> Cmd<Session> {
    let workspace = Workspace::new(&root)?;
    Ok(Session {
        id: NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed),
        root,
        workspace,
        inbox: None,
        project_palette,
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
        .as_mut()
        .filter(|current| current.root == root)
    {
        let mut result = project(current)?;
        current.project_palette = true;
        result.project_palette = true;
        if let Some(inbox) = current.inbox.as_mut() {
            inbox.set_project_palette_path(project_palette_path(&app, &current.root).ok());
        }
        return Ok(Some(result));
    }
    let candidate = session(root, true)?;
    let result = project(&candidate)?;
    state.session = Some(candidate);
    state.health = None;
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
    let path = canonical(dialog_path(path)?)?;
    open_picked_texture(&app, &state, path).map(Some)
}

fn dialog_path(path: tauri_plugin_dialog::FilePath) -> Cmd<PathBuf> {
    path.into_path().map_err(|error| Failure::new("INVALID_ASSET", error.to_string()))
}

fn open_picked_texture(app: &AppHandle, state: &Store, path: PathBuf) -> Cmd<OpenTexture> {
    let mut state = state_lock(&state)?;
    if let Some(current) = state.session.as_mut() {
        if let Ok(relative) = path.strip_prefix(&current.root) {
            let texture = editor_texture(current, &path_id(relative)?)?;
            let linked = current.inbox.is_some();
            let result = OpenTexture {
                project: project(current)?,
                texture,
            };
            drop(state);
            if linked {
                notify(&app);
            }
            return Ok(result);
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
    let mut candidate = session(root.to_path_buf(), false)?;
    let texture = editor_texture(&mut candidate, &asset_id)?;
    let result = OpenTexture {
        project: project(&candidate)?,
        texture,
    };
    state.session = Some(candidate);
    state.health = None;
    state.link_error = None;
    drop(state);
    notify(&app);
    Ok(result)
}

#[tauri::command]
async fn save_new_image(app: AppHandle, state: State<'_, Store>,
    width: u32, height: u32, rgba: Vec<u8>) -> Cmd<Option<Transfer>> {
    let root = state_lock(&state)?.session.as_ref().map(|s| s.root.clone());
    let mut picker = app.dialog().file().set_title("保存新 PNG").set_file_name("texture.png")
        .add_filter("PNG", &["png"]);
    if let Some(root) = &root { picker = picker.set_directory(root); }
    let Some(path) = picker.blocking_save_file() else { return Ok(None); };
    let path = output_path(dialog_path(path)?)?;
    publish_new_png(&path, width, height, &rgba)?;
    let name = path.file_name().expect("published name").to_string_lossy().into_owned();
    let (opened, open_error) = if root.as_ref().is_none_or(|root| path.starts_with(root)) {
        match open_picked_texture(&app, &state, path) {
            Ok(opened) => (Some(opened), None),
            Err(error) => (None, Some(error.message)),
        }
    } else { (None, None) };
    Ok(Some(Transfer { name, paired: false, opened, open_error }))
}

fn output_path(path: PathBuf) -> Cmd<PathBuf> {
    let parent = canonical(path.parent().ok_or_else(|| Failure::new("INVALID_ASSET", "请选择保存目录。"))?.to_path_buf())?;
    Ok(parent.join(path.file_name().ok_or_else(|| Failure::new("INVALID_ASSET", "请选择 PNG 文件名。"))?))
}

#[derive(Serialize)]
struct Transfer {
    name: String,
    paired: bool,
    opened: Option<OpenTexture>,
    open_error: Option<String>,
}

#[tauri::command]
async fn import_png(app: AppHandle, state: State<'_, Store>) -> Cmd<Option<Transfer>> {
    let root = with_session(&state, |s| Ok(s.root.clone()))?;
    let Some(source) = app.dialog().file().set_title("选择要导入的 PNG")
        .add_filter("PNG", &["png"]).blocking_pick_file() else { return Ok(None); };
    let source = dialog_path(source)?;
    let filename = source.file_name().and_then(|name| name.to_str())
        .ok_or_else(|| Failure::new("INVALID_ASSET", "请选择有效的 PNG 文件名。"))?;
    let Some(path) = app.dialog().file().set_title("保存到当前工作区 · 不覆盖")
        .set_directory(&root).set_file_name(filename).add_filter("PNG", &["png"])
        .blocking_save_file() else { return Ok(None); };
    let path = output_path(dialog_path(path)?)?;
    if !path.starts_with(&root) {
        return Err(Failure::new("INVALID_ASSET", "请将导入文件保存到当前工作区内。"));
    }
    let paired = with_session(&state, |session| {
        if root != session.root {
            return Err(Failure::new("INVALID_ASSET", "工作区已切换；未导入图片。"));
        }
        Ok(import_texture_files(&source, &path)?)
    })?;
    let name = path.file_name().expect("published name").to_string_lossy().into_owned();
    let (opened, open_error) = match open_picked_texture(&app, &state, path) {
        Ok(opened) => (Some(opened), None),
        Err(error) => (None, Some(error.message)),
    };
    Ok(Some(Transfer { name, paired, opened, open_error }))
}

#[tauri::command]
async fn export_png(app: AppHandle, state: State<'_, Store>,
    session_id: u64, asset_id: String, expected_revision: u64, frame: Option<u32>) -> Cmd<Option<Transfer>> {
    let suggested = Path::new(&asset_id).file_stem().and_then(|p| p.to_str()).unwrap_or("texture");
    let filename = if let Some(frame) = frame { format!("{suggested}_f{frame}.png") } else { format!("{suggested}_export.png") };
    let Some(path) = app.dialog().file().set_title("导出 PNG 副本 · 不覆盖")
        .set_file_name(filename).add_filter("PNG", &["png"]).blocking_save_file()
    else { return Ok(None); };
    let path = output_path(dialog_path(path)?)?;
    let paired = with_session(&state, |session| {
        if session.id != session_id { return Err(Failure::new("INVALID_ASSET", "工作区已切换；未导出图片。")); }
        Ok(session.workspace.export_texture(&asset_id, expected_revision, &path, frame)?)
    })?;
    let name = path.file_name().expect("published name").to_string_lossy().into_owned();
    Ok(Some(Transfer { name, paired, opened: None, open_error: None }))
}

#[tauri::command]
async fn rescue_texture(
    app: AppHandle,
    state: State<'_, Store>,
    session_id: u64,
    asset_id: String,
    expected_revision: u64,
) -> Cmd<Option<Transfer>> {
    with_session(&state, |session| {
        require_session(session, session_id)?;
        Ok(session.workspace.check_rescue(&asset_id, expected_revision)?)
    })?;
    let stem = Path::new(&asset_id).file_stem().and_then(|s| s.to_str()).unwrap_or("texture");
    let Some(path) = app.dialog().file().set_title("从内存另存草稿")
        .set_file_name(format!("{stem}_recovered.png")).add_filter("PNG", &["png"]).blocking_save_file()
    else { return Ok(None); };
    let path = output_path(dialog_path(path)?)?;
    let paired = with_session(&state, |session| {
        require_session(session, session_id)?;
        Ok(session.workspace.rescue_texture(&asset_id, expected_revision, &path)?)
    })?;
    let name = path.file_name().expect("published name").to_string_lossy().into_owned();
    Ok(Some(Transfer { name, paired, opened: None, open_error: None }))
}

#[tauri::command]
async fn close_workspace(app: AppHandle, state: State<'_, Store>) -> Cmd<()> {
    {
        let mut guard = state_lock(&state)?;
        guard.session = None;
        guard.health = None;
        guard.link_error = None;
    }
    notify(&app);
    Ok(())
}

#[tauri::command]
async fn open_texture(app: AppHandle, state: State<'_, Store>, asset_id: String) -> Cmd<Snapshot> {
    write_snapshot(&app, &state, false, |workspace| workspace.open(&asset_id))
}

fn editor_texture(session: &mut Session, asset_id: &str) -> Cmd<EditorTexture> {
    let (snapshot, external_change) = session.workspace.open_for_editor(asset_id)?;
    if let Some(inbox) = session.inbox.as_mut() {
        if external_change {
            inbox.source_conflict(&snapshot.asset_id);
        } else {
            inbox.observe(&snapshot, false);
        }
    }
    Ok(EditorTexture { snapshot, external_change })
}

#[tauri::command]
async fn open_texture_for_editor(
    app: AppHandle,
    state: State<'_, Store>,
    session_id: u64,
    asset_id: String,
) -> Cmd<EditorTexture> {
    let (texture, linked) = with_session(&state, |session| {
        require_session(session, session_id)?;
        Ok((editor_texture(session, &asset_id)?, session.inbox.is_some()))
    })?;
    if linked { notify(&app); }
    Ok(texture)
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
async fn edit_timeline(
    app: AppHandle,
    state: State<'_, Store>,
    asset_id: String,
    expected_revision: u64,
    action: TimelineAction,
) -> Cmd<Snapshot> {
    write_snapshot(&app, &state, false, |ws| {
        ws.edit_timeline(&asset_id, expected_revision, action)
    })
}

#[tauri::command]
async fn save_timeline(
    app: AppHandle,
    state: State<'_, Store>,
    asset_id: String,
    expected_revision: u64,
) -> Cmd<Snapshot> {
    // This is not a pixel save and must not mark an MCP pixel proposal as saved.
    write_snapshot(&app, &state, false, |ws| {
        ws.save_timeline(&asset_id, expected_revision)
    })
}

#[tauri::command]
async fn preview_append_frame(
    state: State<'_, Store>,
    asset_id: String,
    expected_revision: u64,
    at: usize,
) -> Cmd<Snapshot> {
    with_session(&state, |session| {
        Ok(session
            .workspace
            .preview_append_frame(&asset_id, expected_revision, at)?)
    })
}

#[tauri::command]
async fn save_appended_copy(
    app: AppHandle,
    state: State<'_, Store>,
    asset_id: String,
    expected_revision: u64,
    at: usize,
    file_name: String,
    new_frame: Vec<PixelEdit>,
) -> Cmd<AssetSummary> {
    let result = with_session(&state, |session| {
        Ok(session.workspace.save_appended_copy(
            &asset_id,
            expected_revision,
            at,
            &file_name,
            &new_frame,
        )?)
    })?;
    notify(&app);
    Ok(result)
}

#[tauri::command]
async fn diff_texture(state: State<'_, Store>, asset_id: String) -> Cmd<Diff> {
    with_session(&state, |session| Ok(session.workspace.diff(&asset_id)?))
}

fn require_session(session: &Session, expected: u64) -> Cmd<()> {
    if session.id != expected {
        return Err(Failure::new(
            "STALE_SESSION",
            "工作区已切换，本次色板操作没有执行。",
        ));
    }
    Ok(())
}

fn project_palette_path(app: &AppHandle, root: &Path) -> Cmd<PathBuf> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|error| Failure::new("PALETTE_UNAVAILABLE", error.to_string()))?;
    Ok(dir
        .join("project-palettes")
        .join(format!("{}.json", workspace_key(root)?)))
}

fn project_palette_store(app: &AppHandle, session: &Session, session_id: u64) -> Cmd<PaletteStore> {
    require_session(session, session_id)?;
    if !session.project_palette {
        return Err(Failure::new(
            "PROJECT_REQUIRED",
            "请先打开工作区。单独打开 PNG 不会创建项目色板。",
        ));
    }
    Ok(PaletteStore::open(project_palette_path(
        app,
        &session.root,
    )?)?)
}

#[tauri::command]
async fn read_project_palette(
    app: AppHandle,
    state: State<'_, Store>,
    session_id: u64,
) -> Cmd<PaletteSnapshot> {
    with_session(&state, |session| {
        Ok(project_palette_store(&app, session, session_id)?
            .snapshot()
            .clone())
    })
}

#[tauri::command]
async fn update_project_palette(
    app: AppHandle,
    state: State<'_, Store>,
    session_id: u64,
    expected_revision: String,
    action: PaletteAction,
) -> Cmd<PaletteCommit> {
    with_session(&state, |session| {
        Ok(project_palette_store(&app, session, session_id)?.apply(&expected_revision, action)?)
    })
}

#[tauri::command]
async fn texture_palette(
    state: State<'_, Store>,
    session_id: u64,
    asset_id: String,
    expected_revision: u64,
    scope: PaletteScope,
    offset: usize,
) -> Cmd<PaletteSummary> {
    let snapshot = with_session(&state, |session| {
        require_session(session, session_id)?;
        session
            .workspace
            .verified_snapshot(&asset_id)?
            .filter(|snapshot| snapshot.revision == expected_revision)
            .cloned()
            .ok_or_else(|| Failure::new("STALE_REVISION", "材质草稿已变化，请重新读取用色。"))
    })?;
    let summary = tauri::async_runtime::spawn_blocking(move || {
        let mut summary = summarize_palette(&snapshot, scope)?;
        summary.colors = summary
            .colors
            .into_iter()
            .skip(offset)
            .take(PALETTE_PAGE_SIZE)
            .collect();
        Ok::<_, CoreError>(summary)
    })
    .await
    .map_err(|_| Failure::new("PALETTE_FAILED", "用色统计暂不可用。"))??;
    with_session(&state, |session| {
        require_session(session, session_id)?;
        if session.workspace.verified_snapshot(&asset_id)?.map(|doc| doc.revision) != Some(expected_revision) {
            return Err(Failure::new(
                "STALE_REVISION",
                "材质草稿已变化，请重新读取用色。",
            ));
        }
        Ok(summary)
    })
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
        activity: inbox.map(Inbox::activity).unwrap_or_default(),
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
    if Inbox::is_palette_request(&request) {
        let work = with_link(app, false, |inbox, workspace| {
            inbox.prepare_palette(workspace, request)
        })?;
        let (stamp, result) = tauri::async_runtime::spawn_blocking(move || work.run())
            .await
            .map_err(|_| {
                LinkError::new("PALETTE_FAILED", "The desktop palette worker failed.")
            })??;
        return with_link(app, true, |inbox, workspace| {
            inbox.validate_palette(workspace, &stamp)?;
            inbox.record("inspect", "mcp", &result["data"]);
            Ok(result)
        });
    }
    if matches!(request.method, Method::Audit) {
        let work = with_link(app, false, |inbox, workspace| {
            inbox.prepare_audit(workspace, request)
        })?;
        let (stamp, result) = tauri::async_runtime::spawn_blocking(move || work.run())
            .await
            .map_err(|_| LinkError::new("AUDIT_FAILED", "The desktop audit worker failed."))??;
        return with_link(app, true, |inbox, workspace| {
            inbox.validate_audit(workspace, &stamp)?;
            inbox.record("audit", "mcp", &result["data"]);
            Ok(result)
        });
    }
    let kind = match request.method {
        Method::Probe => "probe",
        Method::List => "list",
        Method::Inspect => "inspect",
        Method::Propose => "propose",
        Method::ProposalStatus => "status",
        Method::Audit => unreachable!("handled above"),
    };
    with_link(app, true, |inbox, workspace| {
        let result = inbox.dispatch(workspace, request)?;
        inbox.record(kind, "mcp", &result["data"]);
        Ok(result)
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
            let mut inbox = Inbox::new(workspace_key(&session.root)?);
            if session.project_palette {
                inbox.set_project_palette_path(project_palette_path(&app, &session.root).ok());
            }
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
            open_texture_for_editor,
            edit_texture,
            undo_texture,
            redo_texture,
            reload_texture,
            save_texture,
            save_new_image,
            import_png,
            export_png,
            rescue_texture,
            diff_texture,
            edit_timeline,
            save_timeline,
            preview_append_frame,
            save_appended_copy,
            texture_palette,
            read_project_palette,
            update_project_palette,
            mcp_state,
            connected_preview,
            health_start,
            health_step,
            health_control,
            set_mcp_enabled,
            version_refs,
            version_compare,
            version_compare_copies,
            version_save_candidate,
            mcp_proposal,
            apply_mcp_proposal,
            reject_mcp_proposal,
        ])
        .run(tauri::generate_context!())
        .expect("failed to open MC Pixel Workbench");
}
