use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAAECAYAAACk7+45AAAAL0lEQVR4AQEkANv/AB89if8fTon/ADY9if82Ton/AE09if9NTon/AGQ9if9kTon/FhUQeR0HOy4AAAAASUVORK5CYII=";
const META: &[u8] =
    br#"{"animation":{"frametime":3,"frames":[{"index":1,"time":2},0,1]},"fixture:retained":true}"#;

struct Pack {
    root: PathBuf,
    png: PathBuf,
    metadata: PathBuf,
}

impl Pack {
    fn new(case: &str) -> Self {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("mc-pixel-{case}-{}-{time}", std::process::id()));
        let png = root.join("assets/test_pack/textures/item/coil.png");
        fs::create_dir_all(png.parent().unwrap()).unwrap();
        fs::write(&png, STANDARD.decode(PNG).unwrap()).unwrap();
        let metadata = png.with_extension("png.mcmeta");
        fs::write(&metadata, META).unwrap();
        Self {
            root,
            png,
            metadata,
        }
    }

    fn original(&self) {
        assert_eq!(fs::read(&self.png).unwrap(), STANDARD.decode(PNG).unwrap());
        assert_eq!(fs::read(&self.metadata).unwrap(), META);
    }
}

impl Drop for Pack {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

struct Client {
    child: Child,
    input: Option<ChildStdin>,
    lines: Receiver<String>,
    id: u64,
}

impl Client {
    fn new(pack: &Pack, allow_save: bool) -> Self {
        Self::with_mode(pack, "--headless", allow_save)
    }

    fn with_mode(pack: &Pack, mode: &str, allow_save: bool) -> Self {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mc-pixel"));
        cmd.args(["mcp", mode])
            .arg(&pack.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        if allow_save {
            cmd.arg("--allow-save");
        }
        let mut child = cmd.spawn().unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let (tx, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in output.lines() {
                match line {
                    Ok(line) => {
                        if tx.send(line).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });
        let mut client = Self {
            child,
            input: Some(input),
            lines,
            id: 0,
        };
        let initialized = client.request(
            "initialize",
            json!({
                "protocolVersion": "2025-11-25", "capabilities": {},
                "clientInfo": {"name": "stdio-regression", "version": "0.1"},
            }),
        );
        assert_eq!(initialized["protocolVersion"], "2025-11-25");
        assert!(
            initialized["capabilities"]["tools"].is_object(),
            "{initialized}"
        );
        client.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        client
    }

    fn send(&mut self, message: &Value) {
        let input = self.input.as_mut().unwrap();
        writeln!(input, "{message}").unwrap();
        input.flush().unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let id = self.id;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let line = self
            .lines
            .recv_timeout(Duration::from_secs(8))
            .expect("MCP supplied no reply");
        let wire = serde_json::from_str::<Value>(&line).expect("MCP stdout contained non-JSON");
        assert_eq!(wire["jsonrpc"], "2.0", "{wire}");
        assert_eq!(wire["id"], id, "{wire}");
        assert!(wire.get("error").is_none(), "{wire}");
        wire["result"].clone()
    }

    fn tool(&mut self, name: &str, arguments: Value) -> Value {
        self.request("tools/call", json!({"name":name,"arguments":arguments}))
    }

    fn asset(&mut self) -> String {
        let listed = self.tool("list_assets", json!({}));
        assert_eq!(listed["isError"], false, "{listed}");
        listed["structuredContent"]["assets"][0]["assetId"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn proposal(&mut self, asset: &str, revision: u64, x: u32, y: u32) -> String {
        let call = self.tool("propose_edit", json!({
            "assetId": asset, "baseRevision": revision, "edits":[{"x":x,"y":y,"rgba":[255,48,9,255]}]
        }));
        assert_eq!(call["isError"], false, "{call}");
        assert_eq!(call["structuredContent"]["diff"]["changedPixels"], 1);
        assert_eq!(call["structuredContent"]["saved"], false);
        call["structuredContent"]["proposalId"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn stop(&mut self) {
        self.input.take();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success(), "{status}");
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("MCP did not exit on stdin EOF");
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.input.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn error(response: &Value, expected: &str) {
    assert_eq!(response["isError"], true, "{response}");
    assert_eq!(
        response["structuredContent"]["code"], expected,
        "{response}"
    );
}

#[test]
fn handshake_list_and_preview_with_no_disk_side_effects() {
    let pack = Pack::new("preview");
    let mut client = Client::new(&pack, false);
    let listing = client.request("tools/list", json!({}));
    let mut names = listing["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "audit_assets",
            "commit_edit",
            "inspect_asset",
            "list_assets",
            "propose_edit"
        ]
    );
    let capabilities = client.tool("list_assets", json!({}));
    let data = &capabilities["structuredContent"];
    assert!(data["sessionId"].as_str().is_some_and(|id| !id.is_empty()));
    assert_eq!(data["capabilities"]["commitMode"], "explicit_target");
    assert_eq!(data["diskSaveEnabled"], false);
    assert_eq!(data["capabilities"]["maxEditPixels"], 4096);
    let id = client.asset();
    let animation = client.tool(
        "inspect_asset",
        json!({"assetId":id,"view":"animation","step":2}),
    );
    assert_eq!(
        animation["structuredContent"]["animation"]["frames"],
        json!([
            {"index":1,"time":2},{"index":0,"time":3},{"index":1,"time":3}
        ])
    );
    let timeline = &animation["structuredContent"]["preview"];
    assert_eq!(timeline["sourceFrame"], 1);
    assert_eq!(timeline["startTick"], 5);
    assert_eq!(timeline["durationTicks"], 3);
    assert_eq!(timeline["timingSource"], "saved");
    assert_eq!(timeline["pixelSource"], "saved");
    assert!(timeline["explicitDurationTicks"].is_null());
    assert_eq!(animation["content"][1]["mimeType"], "image/png");
    let proposal = client.proposal(&id, 0, 0, 2);
    pack.original();
    let diff = client.tool(
        "inspect_asset",
        json!({"assetId":id,"view":"diff","proposalId":proposal}),
    );
    let json = &diff["structuredContent"];
    assert_eq!(
        json["diff"]["bounds"],
        json!({"x":0,"y":2,"width":1,"height":1})
    );
    assert_eq!(json["images"], json!(["before_region", "candidate_region"]));
    let before = &diff["content"][1];
    let after = &diff["content"][2];
    assert_eq!(before["mimeType"], "image/png");
    assert_eq!(after["mimeType"], "image/png");
    let image = STANDARD.decode(after["data"].as_str().unwrap()).unwrap();
    assert_eq!(&image[..8], b"\x89PNG\r\n\x1a\n");
    assert_ne!(before["data"], after["data"]);
    let audit = client.tool("audit_assets", json!({"assetId":id, "proposalId":proposal}));
    assert_eq!(audit["structuredContent"]["scope"], "candidate_local");
    assert!(audit["structuredContent"]["findings"].is_array(), "{audit}");
    assert_eq!(
        client.tool("inspect_asset", json!({"assetId":id, "view":"item"}))["structuredContent"]["preview"]
            ["backend"],
        "unavailable"
    );
    error(&client.tool("inspect_asset", json!({
        "assetId":id,"view":"region","region":{"x":4294967295_u64,"y":0,"width":2,"height":1}
    })), "INVALID_REGION");
    error(
        &client.tool(
            "commit_edit",
            json!({"proposalId":proposal,"target":"disk"}),
        ),
        "SAVE_DISABLED",
    );
    let draft = client.tool(
        "commit_edit",
        json!({"proposalId":proposal,"target":"draft"}),
    );
    assert_eq!(draft["structuredContent"]["state"], "draft");
    assert_eq!(draft["structuredContent"]["dirty"], true);
    error(
        &client.tool(
            "commit_edit",
            json!({"proposalId":proposal,"target":"draft"}),
        ),
        "PROPOSAL_APPLIED",
    );
    let undo = client.tool(
        "commit_edit",
        json!({"proposalId":proposal,"target":"undo"}),
    );
    assert_eq!(undo["structuredContent"]["state"], "undone");
    assert_eq!(undo["structuredContent"]["dirty"], false);
    pack.original();
    client.stop();
}

#[test]
fn explicit_save_is_single_revision_checked_and_preserves_metadata() {
    let pack = Pack::new("save");
    let mut client = Client::new(&pack, true);
    let asset = client.asset();
    let first = client.proposal(&asset, 0, 0, 0);
    let stale = client.proposal(&asset, 0, 1, 0);
    error(
        &client.tool("commit_edit", json!({"proposalId":first,"target":"disk"})),
        "NOT_APPLIED",
    );
    assert_eq!(
        client.tool("commit_edit", json!({"proposalId":first}))["isError"],
        false
    );
    error(
        &client.tool("commit_edit", json!({"proposalId":stale})),
        "STALE_REVISION",
    );
    pack.original();
    let result = client.tool("commit_edit", json!({"proposalId":first,"target":"disk"}));
    assert_eq!(result["structuredContent"]["state"], "saved", "{result}");
    let saved = fs::read(&pack.png).unwrap();
    assert_ne!(saved, STANDARD.decode(PNG).unwrap());
    assert_eq!(fs::read(&pack.metadata).unwrap(), META);
    error(
        &client.tool("commit_edit", json!({"proposalId":first,"target":"disk"})),
        "UNKNOWN_PROPOSAL",
    );
    assert_eq!(fs::read(&pack.png).unwrap(), saved);
    client.stop();
}

#[test]
fn desktop_core_owner_excludes_headless_process() {
    let pack = Pack::new("desktop-lock");
    let owner = texture_core::Workspace::new(&pack.root).unwrap();
    let blocked = Command::new(env!("CARGO_BIN_EXE_mc-pixel"))
        .args(["mcp", "--headless"])
        .arg(&pack.root)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!blocked.status.success());
    assert!(blocked.stdout.is_empty());
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("WORKSPACE_BUSY"));
    drop(owner);
    Client::new(&pack, false).stop();
    pack.original();
}

#[test]
fn external_metadata_blocks_save_and_second_server_cannot_own_workspace() {
    let pack = Pack::new("exclusive");
    let mut client = Client::new(&pack, true);
    // A second process resolves the same root through a different spelling.
    let blocked = Command::new(env!("CARGO_BIN_EXE_mc-pixel"))
        .args(["mcp", "--headless"])
        .arg(pack.root.join("."))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!blocked.status.success());
    assert!(blocked.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&blocked.stderr).contains("WORKSPACE_BUSY"),
        "{blocked:?}"
    );
    let asset = client.asset();
    let proposal = client.proposal(&asset, 0, 0, 0);
    assert_eq!(
        client.tool("commit_edit", json!({"proposalId":proposal}))["isError"],
        false
    );
    let external = br#"{"animation":{"frametime":9}}"#;
    fs::write(&pack.metadata, external).unwrap();
    error(
        &client.tool(
            "commit_edit",
            json!({"proposalId":proposal,"target":"disk"}),
        ),
        "EXTERNAL_CHANGE",
    );
    assert_eq!(fs::read(&pack.png).unwrap(), STANDARD.decode(PNG).unwrap());
    assert_eq!(fs::read(&pack.metadata).unwrap(), external);
    client.stop();
    Client::new(&pack, false).stop();
}

const PALETTE_PROBE: &[u8] = include_bytes!(
    "../../../fixtures/sample-pack/assets/workbench/textures/block/palette_probe.png"
);
const PALETTE_META: &[u8] = include_bytes!(
    "../../../fixtures/sample-pack/assets/workbench/textures/block/palette_probe.png.mcmeta"
);
const PALETTE_ID: &str = "assets/test_pack/textures/item/palette_probe.png";

#[test]
fn headless_palette_counts_physical_pixels_and_invalidates_stale_pages() {
    let pack = Pack::new("palette-stdio");
    let png = pack.root.join(PALETTE_ID);
    let metadata = png.with_extension("png.mcmeta");
    fs::write(&png, PALETTE_PROBE).unwrap();
    fs::write(&metadata, PALETTE_META).unwrap();
    let mut client = Client::new(&pack, true);
    let scope = |scope: &str| json!({"view":"palette","assetId":PALETTE_ID,"scope":scope});
    let result = client.tool("inspect_asset", scope("frame"));
    let frame = &result["structuredContent"];
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(frame["source"], "saved");
    assert_eq!(frame["sourceFrame"], 0);
    assert_eq!(frame["totalPixels"], 4);
    assert_eq!(frame["transparentPixels"], 1);
    assert_eq!(
        frame["colors"],
        json!([{"rgba":"#102030FF","count":2},{"rgba":"#10203080","count":1}])
    );
    let unplayed = client.tool(
        "inspect_asset",
        json!({"view":"palette","assetId":PALETTE_ID,"scope":"frame","frameIndex":2}),
    );
    assert_eq!(
        unplayed["structuredContent"]["colors"][0],
        json!({"rgba":"#00FF00FF","count":3})
    );

    let mut request = scope("source_sheet");
    request["limit"] = json!(2);
    let first = client.tool("inspect_asset", request.clone());
    assert_eq!(first["isError"], false, "{first}");
    assert!(
        first["content"]
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| entry["type"] != "image")
    );
    let data = &first["structuredContent"];
    assert_eq!(data["totalPixels"], 12);
    assert_eq!(data["distinctVisibleColors"], 4);
    assert_eq!(data["transparentPixels"], 2);
    assert_eq!(data["sourceFrame"], Value::Null);
    assert_eq!(
        data["colors"],
        json!([{"rgba":"#00FF00FF","count":3},{"rgba":"#102030FF","count":3}])
    );
    assert_eq!(data["nextOffset"], 2);
    request["offset"] = data["nextOffset"].clone();
    request["snapshotId"] = data["snapshotId"].clone();
    let second = client.tool("inspect_asset", request.clone());
    assert_eq!(
        second["structuredContent"]["snapshotId"],
        data["snapshotId"]
    );
    assert_eq!(second["structuredContent"]["source"], "saved");
    assert_eq!(second["structuredContent"]["nextOffset"], Value::Null);
    assert_eq!(
        second["structuredContent"]["colors"],
        json!([{"rgba":"#0000FFFF","count":2},{"rgba":"#10203080","count":2}])
    );
    let mut different_scope = request.clone();
    different_scope["scope"] = json!("frame");
    error(
        &client.tool("inspect_asset", different_scope),
        "STALE_PALETTE_SNAPSHOT",
    );
    let mut different_asset = request.clone();
    different_asset["assetId"] = json!("assets/test_pack/textures/item/coil.png");
    error(
        &client.tool("inspect_asset", different_asset),
        "STALE_PALETTE_SNAPSHOT",
    );
    error(
        &client.tool(
            "inspect_asset",
            json!({"view":"palette","assetId":PALETTE_ID,"offset":2}),
        ),
        "INVALID_PAGE",
    );
    error(
        &client.tool(
            "inspect_asset",
            json!({"view":"palette","assetId":PALETTE_ID,"limit":65}),
        ),
        "INVALID_PAGE",
    );
    error(
        &client.tool(
            "inspect_asset",
            json!({"view":"palette","assetId":PALETTE_ID,"scope":"source_sheet","frameIndex":0}),
        ),
        "INVALID_PALETTE_SCOPE",
    );
    error(
        &client.tool("inspect_asset", json!({"view":"palette","scope":"project"})),
        "PROJECT_PALETTE_UNAVAILABLE",
    );

    let proposed = client.tool(
        "propose_edit",
        json!({
            "assetId":PALETTE_ID,
            "baseRevision":data["revision"],
            "edits":[{"x":1,"y":0,"rgba":[16,32,48,255]}],
        }),
    );
    assert_eq!(proposed["isError"], false, "{proposed}");
    assert_eq!(
        client.tool(
            "commit_edit",
            json!({
                "proposalId":proposed["structuredContent"]["proposalId"],
                "target":"draft",
            })
        )["isError"],
        false
    );
    error(
        &client.tool("inspect_asset", request.clone()),
        "STALE_PALETTE_SNAPSHOT",
    );
    let draft = client.tool("inspect_asset", scope("source_sheet"));
    assert_eq!(draft["structuredContent"]["source"], "draft");
    assert_eq!(
        draft["structuredContent"]["colors"][0],
        json!({"rgba":"#102030FF","count":4})
    );
    assert_eq!(fs::read(&png).unwrap(), PALETTE_PROBE);
    assert_eq!(fs::read(&metadata).unwrap(), PALETTE_META);
    client.stop();

    let mut reopened = Client::new(&pack, false);
    error(
        &reopened.tool("inspect_asset", request),
        "STALE_PALETTE_SNAPSHOT",
    );
    assert_eq!(
        reopened.tool("inspect_asset", scope("source_sheet"))["structuredContent"]["source"],
        "saved"
    );
    reopened.stop();
}

#[test]
fn palette_color_budget_fails_without_incomplete_totals() {
    let pack = Pack::new("palette-budget");
    let image = texture_core::Snapshot {
        asset_id: PALETTE_ID.into(),
        revision: 0,
        width: 257,
        height: 256,
        source_bit_depth: 8,
        rgba: (0u32..257 * 256)
            .flat_map(|i| {
                let [_, r, g, b] = i.to_be_bytes();
                [r, g, b, 255]
            })
            .collect(),
        writable: true,
        alpha_writable: true,
        read_only_reason: None,
        dirty: false,
        animation: None,
        animation_error: None,
        timeline: None,
        can_undo: false,
        can_redo: false,
    };
    let png = pack.root.join(PALETTE_ID);
    let original = texture_core::snapshot_png(&image).unwrap();
    fs::write(&png, &original).unwrap();
    // This first page is tiny, but reporting exact totals still requires the full census.
    let mut client = Client::new(&pack, false);
    let result = client.tool(
        "inspect_asset",
        json!({"view":"palette","assetId":PALETTE_ID,"scope":"source_sheet","limit":1}),
    );
    error(&result, "LIMIT_EXCEEDED");
    assert!(result["structuredContent"].get("totalPixels").is_none());
    assert!(result["structuredContent"].get("colors").is_none());
    assert_eq!(fs::read(&png).unwrap(), original);
    client.stop();
}

#[cfg(windows)]
mod desktop_link {
    use super::*;
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    };
    use texture_link::{DesktopServer, LinkError, Method, Request, workspace_key};

    const ASSET: &str = "assets/test_pack/textures/item/coil.png";

    #[derive(Default)]
    struct State {
        requests: Mutex<Vec<Method>>,
        session_changed: AtomicBool,
        gui_applied: AtomicBool,
        gui_stale: AtomicBool,
    }

    struct TestServer {
        stop: Option<tokio::sync::oneshot::Sender<()>>,
        thread: Option<thread::JoinHandle<()>>,
    }

    impl TestServer {
        fn start(key: String, state: Arc<State>) -> Self {
            let (ready_tx, ready) = mpsc::sync_channel(1);
            let (stop, ended) = tokio::sync::oneshot::channel();
            let thread = thread::spawn(move || {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap()
                    .block_on(async move {
                        let server = match DesktopServer::bind() {
                            Ok(server) => {
                                ready_tx.send(Ok(())).unwrap();
                                server
                            }
                            Err(error) => {
                                ready_tx.send(Err(error)).unwrap();
                                return;
                            }
                        };
                        tokio::select! {
                            _ = ended => {},
                            result = server.run(move |request| {
                                let key = key.clone();
                                let state = Arc::clone(&state);
                                async move { handle(request, &key, &state) }
                            }) => panic!("Reader ended before the test stopped it: {result:?}"),
                        }
                    });
            });
            ready.recv_timeout(Duration::from_secs(5)).unwrap()
                .expect("Cannot bind the test endpoint; close an existing Workbench link before running this test");
            Self {
                stop: Some(stop),
                thread: Some(thread),
            }
        }
    }

    impl Drop for TestServer {
        fn drop(&mut self) {
            let _ = self.stop.take().unwrap().send(());
            let _ = self.thread.take().unwrap().join();
        }
    }

    fn handle(request: Request, key: &str, state: &State) -> texture_link::Result<Value> {
        request.require_workspace(Some(key))?;
        state.requests.lock().unwrap().push(request.method);
        let session = if state.session_changed.load(Ordering::SeqCst) {
            "fixture_second"
        } else {
            "fixture_first"
        };
        if request.method == Method::Probe {
            assert_eq!(request.params, json!({}));
            return Ok(json!({"data": {"mode": "desktop", "workspaceSession": session}}));
        }
        if request.params["workspaceSession"] != session {
            return Err(LinkError::new(
                "STALE_LINK_SESSION",
                "Reconnect to the current Workbench session.",
            ));
        }
        let result = match request.method {
            Method::List => json!({
                "data": {
                    "assets":[{"assetId":ASSET,"sizeBytes":100}],"nextOffset":null,
                    "mode":"desktop","diskSaveEnabled":false,"sessionId":"public-session-fixture"
                }
            }),
            Method::Inspect if request.params["view"] == "palette" => {
                assert_eq!(request.params["scope"], "project");
                assert_eq!(request.params["offset"], 2);
                assert_eq!(request.params["limit"], 2);
                assert_eq!(request.params["snapshotId"], "isolated-snapshot");
                assert!(request.params["assetId"].is_null());
                assert!(request.params["frameIndex"].is_null());
                json!({"data": {
                    "source":"saved", "scope":"project", "snapshotId":"isolated-snapshot",
                    "swatches":[{"groupId":"g1","id":"s3","name":"Warm glow","rgba":"#C1A08085"}],
                    "swatchCount":3, "nextOffset":null
                }})
            }
            Method::Inspect => {
                let id = request.params["assetId"].as_str().unwrap();
                let data = json!({"assetId": id, "revision": 7, "images": ["source_region"]});
                match id {
                    "invalid-image" => json!({"data": data, "images": ["A".repeat(65_537)]}),
                    "private" => json!({"data": {"assetId": "D:\\test-private\\fixture.png"}}),
                    "leaked-token" => json!({"data": {"proposalId": format!("p_{session}_1")}}),
                    "leaked-field" => json!({"data": {"workspaceSession": "public-looking"}}),
                    "leaked-key" => json!({"data": {"details": key}}),
                    _ => json!({"data":data,"images":[PNG]}),
                }
            }
            Method::Audit => {
                assert_eq!(request.params["proposalId"], "fixture-proposal");
                json!({"data": {"scope":"candidate_local","findings":[],"findingCount":0}})
            }
            Method::Propose => {
                assert_eq!(request.params["baseRevision"], 7);
                assert_eq!(
                    request.params["edits"],
                    json!([{"x":1,"y":2,"rgba":[255,48,9,255]}])
                );
                json!({"data": {"proposalId":"fixture-proposal","assetId":ASSET,"state":"proposal","saved":false}})
            }
            Method::ProposalStatus => {
                assert_eq!(
                    request.params,
                    json!({"workspaceSession":session,"proposalId":"fixture-proposal"})
                );
                let applied = state.gui_applied.load(Ordering::SeqCst);
                let status = if state.gui_stale.load(Ordering::SeqCst) {
                    "stale"
                } else if applied {
                    "draft"
                } else {
                    "proposal"
                };
                json!({"data": {"proposalId":"fixture-proposal","state":status,"saved":false}})
            }
            Method::Probe => unreachable!(),
        };
        Ok(result)
    }

    fn failed_start(pack: &Pack, extra: &[&str]) -> String {
        let result = Command::new(env!("CARGO_BIN_EXE_mc-pixel"))
            .args(["mcp", "--desktop"])
            .arg(&pack.root)
            .args(extra)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(!result.status.success(), "{result:?}");
        assert!(result.stdout.is_empty(), "non-MCP output on stdout");
        String::from_utf8(result.stderr).unwrap()
    }

    #[test]
    fn desktop_stdio_forwards_only_safe_operations_through_the_real_pipe() {
        let pack = Pack::new("gui-pipe");
        let other_pack = Pack::new("different-gui-root");
        let key = workspace_key(&pack.root).unwrap();
        let gui_authority = texture_core::Workspace::new(&pack.root).unwrap();
        let state = Arc::new(State::default());
        let server = TestServer::start(key, Arc::clone(&state));
        let mut client = Client::with_mode(&pack, "--desktop", false);
        let listing = client.request("tools/list", json!({}));
        let tools = listing["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 5);
        let commit = tools
            .iter()
            .find(|tool| tool["name"] == "commit_edit")
            .unwrap();
        assert_eq!(commit["annotations"]["readOnlyHint"], true);
        assert_eq!(commit["annotations"]["destructiveHint"], false);
        let public_receipt = client.tool("list_assets", json!({}));
        assert_eq!(
            public_receipt["structuredContent"]["sessionId"],
            "public-session-fixture"
        );
        assert!(!public_receipt.to_string().contains("fixture_first"));
        let id = client.asset();
        assert_eq!(id, ASSET);
        let project = client.tool("inspect_asset", json!({
            "view":"palette","scope":"project","limit":2,"offset":2,"snapshotId":"isolated-snapshot",
        }));
        assert_eq!(project["isError"], false, "{project}");
        assert_eq!(project["structuredContent"]["source"], "saved");
        assert_eq!(
            project["structuredContent"]["swatches"][0]["rgba"],
            "#C1A08085"
        );
        assert_eq!(project["structuredContent"]["nextOffset"], Value::Null);
        assert!(!project.to_string().contains("fixture_first"));

        let inspect = client.tool("inspect_asset", json!({"assetId":id,"view":"region"}));
        assert_eq!(inspect["structuredContent"]["revision"], 7);
        assert_eq!(inspect["content"][1]["mimeType"], "image/png");
        assert_eq!(inspect["content"][1]["data"], PNG);
        assert!(!inspect.to_string().contains("fixture_first"));
        error(
            &client.tool(
                "inspect_asset",
                json!({"assetId":"private", "view":"region"}),
            ),
            "INVALID_DESKTOP_RESPONSE",
        );
        error(
            &client.tool(
                "inspect_asset",
                json!({"assetId":"invalid-image", "view":"region"}),
            ),
            "INVALID_DESKTOP_RESPONSE",
        );

        for asset in ["leaked-token", "leaked-key", "leaked-field"] {
            let result = client.tool("inspect_asset", json!({"assetId":asset}));
            error(&result, "INVALID_DESKTOP_RESPONSE");
            assert!(!result.to_string().contains("fixture_first"));
        }
        error(
            &client.tool("audit_assets", json!({})),
            "DESKTOP_AUDIT_REQUIRES_ASSET",
        );
        assert!(!state.requests.lock().unwrap().contains(&Method::Audit));
        let oversized = vec![json!({"x":1,"y":2,"rgba":[255,48,9,255]}); 513];
        error(
            &client.tool(
                "propose_edit",
                json!({
                    "assetId":id,"baseRevision":7,"edits":oversized
                }),
            ),
            "INVALID_EDITS",
        );
        let proposal = client.tool(
            "propose_edit",
            json!({
                "assetId":id,"baseRevision":7,"edits":[{"x":1,"y":2,"rgba":[255,48,9,255]}]
            }),
        );
        assert_eq!(proposal["structuredContent"]["state"], "proposal");
        assert_eq!(proposal["structuredContent"]["saved"], false);
        let audit = client.tool(
            "audit_assets",
            json!({"assetId":id,"proposalId":"fixture-proposal"}),
        );
        assert_eq!(audit["structuredContent"]["scope"], "candidate_local");
        for target in ["draft", "disk", "undo"] {
            let status = client.tool(
                "commit_edit",
                json!({"proposalId":"fixture-proposal","target":target}),
            );
            let result = &status["structuredContent"];
            assert_eq!(result["state"], "proposal", "{status}");
            assert_eq!(result["requestedTarget"], target);
            assert_eq!(result["requiresGuiAction"], true);
            assert_eq!(result["mutatedByTool"], false);
            assert_eq!(result["saved"], false);
        }
        state.gui_applied.store(true, Ordering::SeqCst);
        let status = client.tool(
            "commit_edit",
            json!({"proposalId":"fixture-proposal","target":"draft"}),
        );
        assert_eq!(status["structuredContent"]["state"], "draft");
        assert_eq!(status["structuredContent"]["requiresGuiAction"], false);

        state.gui_stale.store(true, Ordering::SeqCst);
        let stale_proposal = client.tool(
            "commit_edit",
            json!({"proposalId":"fixture-proposal","target":"disk"}),
        );
        assert_eq!(stale_proposal["structuredContent"]["state"], "stale");
        assert_eq!(
            stale_proposal["structuredContent"]["requiresGuiAction"],
            false
        );
        assert_eq!(stale_proposal["structuredContent"]["saved"], false);
        let no_match = failed_start(&other_pack, &[]);
        assert!(no_match.contains("NO_MATCHING_WORKSPACE"), "{no_match}");
        assert!(!other_pack.root.join(".mc-pixel-workspace.lock").exists());
        assert!(failed_start(&pack, &["--allow-save"]).contains("does not accept write flags"));
        state.session_changed.store(true, Ordering::SeqCst);
        let stale = client.tool("list_assets", json!({}));
        error(&stale, "STALE_LINK_SESSION");
        assert_eq!(
            state
                .requests
                .lock()
                .unwrap()
                .iter()
                .filter(|&method| *method == Method::Probe)
                .count(),
            1
        );
        assert_eq!(
            state
                .requests
                .lock()
                .unwrap()
                .iter()
                .filter(|&method| *method == Method::Propose)
                .count(),
            1
        );

        client.stop();
        drop(server);
        let disconnected = failed_start(&other_pack, &[]);
        assert!(disconnected.contains("GUI_UNAVAILABLE"), "{disconnected}");
        assert!(!other_pack.root.join(".mc-pixel-workspace.lock").exists());
        drop(gui_authority);
        pack.original();
        other_pack.original();
    }
}

#[test]
fn repeated_headless_inspection_sees_replaced_png_and_sidecar() {
    let pack = Pack::new("cached-replaced-assets");
    let mut client = Client::new(&pack, false);
    let asset = "assets/test_pack/textures/item/coil.png";
    let palette = || json!({"view":"palette","assetId":asset,"scope":"source_sheet","limit":1});
    let first = client.tool("inspect_asset", palette());
    let data = &first["structuredContent"];
    assert_eq!(data["totalPixels"], 8);
    assert_eq!(data["source"], "saved");
    let mut next = palette();
    next["snapshotId"] = data["snapshotId"].clone();
    next["offset"] = data["nextOffset"].clone();
    let animation = || json!({"view":"animation","assetId":asset,"step":0});
    fs::write(&pack.metadata, br#"{"animation":{"frametime":8}}"#).unwrap();
    let timeline = client.tool("inspect_asset", animation());
    assert_eq!(timeline["structuredContent"]["preview"]["durationTicks"], 8);
    error(
        &client.tool("inspect_asset", next),
        "STALE_PALETTE_SNAPSHOT",
    );
    let replacement = pack.root.join("replacement.png");
    texture_core::publish_new_png(&replacement, 1, 1, &[200, 20, 30, 255]).unwrap();
    let replacement_bytes = fs::read(replacement).unwrap();
    fs::write(&pack.png, &replacement_bytes).unwrap();
    let refreshed = client.tool("inspect_asset", palette());
    let refreshed = &refreshed["structuredContent"];
    assert_eq!(refreshed["source"], "saved");
    assert_eq!(refreshed["totalPixels"], 1);
    assert_eq!(refreshed["colors"][0]["rgba"], "#C8141EFF");
    assert_ne!(refreshed["snapshotId"], data["snapshotId"]);
    assert_eq!(fs::read(&pack.png).unwrap(), replacement_bytes);
    assert_eq!(
        fs::read(&pack.metadata).unwrap(),
        br#"{"animation":{"frametime":8}}"#
    );
    client.stop();
}
