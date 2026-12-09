#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

use serde::Serialize;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;
use texture_core::{AssetSummary, Diff, Error as CoreError, PixelEdit, Snapshot, Workspace};

#[derive(Serialize)]
struct Failure {
    code: &'static str,
    message: String,
}

impl Failure {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }
}

impl From<CoreError> for Failure {
    fn from(error: CoreError) -> Self {
        Self::new(error.code(), error.to_string())
    }
}

struct Session {
    root: PathBuf,
    workspace: Workspace,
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

type Store = Mutex<Option<Session>>;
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
        name: session.root.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "本地工作区".to_owned()),
        assets: session.workspace.list_assets()?,
    })
}

fn session(root: PathBuf) -> Cmd<Session> {
    let workspace = Workspace::new(&root)?;
    Ok(Session { root, workspace })
}

fn state_lock(state: &Store) -> Cmd<std::sync::MutexGuard<'_, Option<Session>>> {
    state.lock()
        .map_err(|_| Failure::new("STATE_UNAVAILABLE", "工作区状态不可用，请重启工坊。"))
}

fn with_workspace<T>(
    state: &Store,
    run: impl FnOnce(&mut Workspace) -> texture_core::Result<T>,
) -> Cmd<T> {
    let mut state = state_lock(state)?;
    let current = state.as_mut().ok_or_else(|| Failure::new("NO_WORKSPACE", "请先打开工作区。"))?;
    Ok(run(&mut current.workspace)?)
}

#[tauri::command]
async fn pick_workspace(app: AppHandle, state: State<'_, Store>) -> Cmd<Option<Project>> {
    let Some(path) = app.dialog().file().set_title("选择 Minecraft 工程或资源包")
        .blocking_pick_folder() else {
        return Ok(None);
    };
    let root = canonical(path.into_path().map_err(|error| Failure::new("INVALID_DIRECTORY", error.to_string()))?)?;
    let mut state = state_lock(&state)?;
    if let Some(current) = state.as_ref().filter(|current| current.root == root) {
        return Ok(Some(project(current)?));
    }
    let candidate = session(root)?;
    let result = project(&candidate)?;
    *state = Some(candidate);
    Ok(Some(result))
}

#[tauri::command]
async fn pick_texture(app: AppHandle, state: State<'_, Store>) -> Cmd<Option<OpenTexture>> {
    let Some(path) = app.dialog().file().set_title("打开 PNG 材质").add_filter("PNG", &["png"])
        .blocking_pick_file() else {
        return Ok(None);
    };
    let path = canonical(path.into_path().map_err(|error| Failure::new("INVALID_ASSET", error.to_string()))?)?;
    let mut state = state_lock(&state)?;
    if let Some(current) = state.as_mut() {
        if let Ok(relative) = path.strip_prefix(&current.root) {
            let snapshot = current.workspace.open(&path_id(relative)?)?;
            return Ok(Some(OpenTexture { project: project(current)?, snapshot }));
        }
    }
    let parent = path.parent().ok_or_else(|| Failure::new("INVALID_ASSET", "无法确定 PNG 所在目录。"))?;
    let root = parent.ancestors()
        .find(|path| path.file_name().is_some_and(|name| name == "assets"))
        .and_then(Path::parent)
        .unwrap_or(parent);
    let asset_id = path_id(path.strip_prefix(root).map_err(|error| Failure::new("INVALID_ASSET", error.to_string()))?)?;
    let mut candidate = session(root.to_path_buf())?;
    let snapshot = candidate.workspace.open(&asset_id)?;
    let result = OpenTexture { project: project(&candidate)?, snapshot };
    *state = Some(candidate);
    Ok(Some(result))
}

#[tauri::command]
async fn close_workspace(state: State<'_, Store>) -> Cmd<()> {
    *state_lock(&state)? = None;
    Ok(())
}

#[tauri::command]
async fn open_texture(state: State<'_, Store>, asset_id: String) -> Cmd<Snapshot> {
    with_workspace(&state, |workspace| workspace.open(&asset_id))
}

#[tauri::command]
async fn edit_texture(state: State<'_, Store>, asset_id: String, expected_revision: u64, edits: Vec<PixelEdit>) -> Cmd<Snapshot> {
    with_workspace(&state, |workspace| workspace.edit(&asset_id, expected_revision, &edits))
}

#[tauri::command]
async fn undo_texture(state: State<'_, Store>, asset_id: String, expected_revision: u64) -> Cmd<Snapshot> {
    with_workspace(&state, |workspace| workspace.undo(&asset_id, expected_revision))
}

#[tauri::command]
async fn redo_texture(state: State<'_, Store>, asset_id: String, expected_revision: u64) -> Cmd<Snapshot> {
    with_workspace(&state, |workspace| workspace.redo(&asset_id, expected_revision))
}

#[tauri::command]
async fn reload_texture(state: State<'_, Store>, asset_id: String, expected_revision: u64) -> Cmd<Snapshot> {
    with_workspace(&state, |workspace| workspace.reload(&asset_id, expected_revision))
}

#[tauri::command]
async fn save_texture(state: State<'_, Store>, asset_id: String, expected_revision: u64) -> Cmd<Snapshot> {
    with_workspace(&state, |workspace| workspace.save(&asset_id, expected_revision))
}

#[tauri::command]
async fn diff_texture(state: State<'_, Store>, asset_id: String) -> Cmd<Diff> {
    with_workspace(&state, |workspace| workspace.diff(&asset_id))
}

fn main() {
    tauri::Builder::default()
        .manage(Store::default())
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            pick_workspace, pick_texture, close_workspace, open_texture, edit_texture,
            undo_texture, redo_texture, reload_texture, save_texture, diff_texture,
        ])
        .run(tauri::generate_context!())
        .expect("failed to open MC Pixel Workbench");
}
