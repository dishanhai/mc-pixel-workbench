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
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mc-pixel"));
        cmd.args(["mcp", "--headless"])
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
