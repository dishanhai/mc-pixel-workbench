use super::*;
use serde_json::json;
use std::{
    io::{BufRead, BufReader as StdBufReader},
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::Security::{
    Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW, GetSecurityInfo, SE_FILE_OBJECT,
    },
    DACL_SECURITY_INFORMATION,
};

struct Host(Child);

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn unique_endpoint(sid: &str) -> String {
    format!(
        "{}.test.{}.{}",
        pipe_name(sid),
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )
}

fn start_host(endpoint: &str, workspace_key: &str) -> Host {
    let mut host = Host(
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "win::tests::subprocess_server",
                "--nocapture",
            ])
            .env("PIXEL_LINK_TEST_ENDPOINT", endpoint)
            .env("PIXEL_LINK_TEST_WORKSPACE", workspace_key)
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    let output = host.0.stdout.take().unwrap();
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        for line in StdBufReader::new(output).lines() {
            if line.is_ok_and(|line| line.contains("PIXEL_LINK_TEST_READY")) {
                let _ = send.send(());
                break;
            }
        }
    });
    receive
        .recv_timeout(Duration::from_secs(10))
        .expect("test child did not bind its pipe");
    host
}

#[test]
#[ignore = "spawned by cross_process_native_link"]
fn subprocess_server() {
    let Ok(endpoint) = std::env::var("PIXEL_LINK_TEST_ENDPOINT") else {
        return;
    };
    let key = std::env::var("PIXEL_LINK_TEST_WORKSPACE").unwrap();
    runtime().block_on(async move {
        let pipe = bind_at(&current_sid().unwrap(), &endpoint).unwrap();
        println!("PIXEL_LINK_TEST_READY");
        run(pipe, move |request| {
            let matched = request.require_workspace(Some(&key));
            async move {
                matched?;
                if request.params["large"] == true {
                    return Ok(json!({"tooLarge": "x".repeat(MAX_RESPONSE_BYTES)}));
                }
                Ok(json!({"method":request.method,"pid":std::process::id()}))
            }
        })
        .await
        .unwrap();
    });
}

async fn raw_result(endpoint: &str, bytes: &[u8]) -> ReplyBody {
    let mut pipe = connect_at(endpoint).unwrap();
    verify_server(&pipe, &current_sid().unwrap()).unwrap();
    pipe.write_all(bytes).await.unwrap();
    let reply = read_frame::<Reply, _>(&mut pipe, MAX_RESPONSE_BYTES, CLIENT_TIMEOUT)
        .await
        .unwrap();
    let _ = timeout(ACK_TIMEOUT, async {
        pipe.write_all(&[ACK]).await?;
        pipe.read(&mut [0]).await
    })
    .await;
    reply.body
}

fn code(reply: ReplyBody) -> String {
    match reply {
        ReplyBody::Error(err) => err.code,
        ReplyBody::Ok(_) => panic!("expected a link error, got success"),
    }
}

#[test]
fn cross_process_native_link() {
    let here = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let key = workspace_key(here.path()).unwrap();
    let wrong_root = workspace_key(other.path()).unwrap();
    assert_eq!(key, workspace_key(&here.path().join(".")).unwrap());
    assert_ne!(key, wrong_root);
    let sid = current_sid().unwrap();
    let endpoint = unique_endpoint(&sid);
    let host = start_host(&endpoint, &key);
    runtime().block_on(async {
        let make = |workspace_key: &str, method: Method, params| Request {
            workspace_key: workspace_key.to_owned(), method, params,
        };
        let addr = endpoint.as_str();
        let probe = exchange(addr, &sid, make(&key, Method::Probe, json!({}))).await.unwrap();
        assert_eq!(probe["method"], "probe");
        assert_eq!(probe["pid"], u64::from(host.0.id()));
        assert_ne!(probe["pid"], u64::from(std::process::id()));

        let second = bind_at(&sid, addr).unwrap_err();
        assert_eq!(second.code, "DESKTOP_LINK_BUSY");
        let wrong = exchange(addr, &sid, make(&wrong_root, Method::List, json!({}))).await.unwrap_err();
        assert_eq!(wrong.code, "NO_MATCHING_WORKSPACE");
        let unverified = exchange(addr, "S-1-5-19-not-our-sid", make(&key, Method::Propose, json!({}))).await.unwrap_err();
        assert_eq!(unverified.code, "UNVERIFIED_DESKTOP");

        // On a malformed connection the listener must recover, not exit or dispatch a mutation.
        // The previous unverified client sent nothing; give its disconnect event time to be handled.
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert_eq!(code(raw_result(addr, b"not JSON\n").await), "INVALID_FRAME");
        let bad_method = format!(
            "{{\"version\":1,\"request\":{{\"workspaceKey\":\"{key}\",\"method\":\"save\",\"params\":{{}}}}}}\n"
        );
        assert_eq!(code(raw_result(addr, bad_method.as_bytes()).await), "INVALID_FRAME");

        let bad_version = encode_frame(&Envelope {
            version: WIRE_VERSION + 1, request: make(&key, Method::List, json!({})),
        }, MAX_REQUEST_BYTES, "REQUEST_TOO_LARGE").unwrap();
        assert_eq!(code(raw_result(addr, &bad_version).await), "PROTOCOL_MISMATCH");

        let too_much = exchange(addr, &sid, make(&key, Method::Propose, json!({"body":"q".repeat(MAX_REQUEST_BYTES)}))).await.unwrap_err();
        assert_eq!(too_much.code, "REQUEST_TOO_LARGE");
        let mut oversized = vec![b'x'; MAX_REQUEST_BYTES];
        oversized.push(b'\n');
        assert_eq!(code(raw_result(addr, &oversized).await), "FRAME_TOO_LARGE");
        let too_much = exchange(addr, &sid, make(&key, Method::Inspect, json!({"large":true}))).await.unwrap_err();
        assert_eq!(too_much.code, "RESPONSE_TOO_LARGE");

        // A client holding an incomplete request cannot indefinitely monopolize the only slot.
        let mut idle = connect_at(addr).unwrap();
        idle.write_all(b"{").await.unwrap();
        let busy = exchange(addr, &sid, make(&key, Method::Probe, json!({})))
            .await
            .unwrap_err();
        assert_eq!(busy.code, "DESKTOP_LINK_BUSY");
        let timed = read_frame::<Reply, _>(&mut idle, MAX_RESPONSE_BYTES, CLIENT_TIMEOUT).await.unwrap();
        assert_eq!(code(timed.body), "LINK_TIMEOUT");
        idle.write_all(&[ACK]).await.unwrap();
        let _ = timeout(ACK_TIMEOUT, idle.read(&mut [0])).await;
        drop(idle);
        exchange(addr, &sid, make(&key, Method::Probe, json!({}))).await.expect("listener recovers after a partial message");
    });
}

#[test]
fn kernel_pipe_acl_has_only_system_and_the_current_user() {
    let _runtime = runtime();
    let _enter = _runtime.enter();
    let sid = current_sid().unwrap();
    let server = bind_at(&sid, &unique_endpoint(&sid)).unwrap();
    let mut descriptor = null_mut();
    // SAFETY: server is live and GetSecurityInfo returns the allocated descriptor in the out pointer.
    assert_eq!(
        unsafe {
            GetSecurityInfo(
                server.as_raw_handle(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                &mut descriptor,
            )
        },
        0
    );
    let _descriptor = LocalMemory(descriptor);
    let mut encoded = null_mut();
    let mut size = 0;
    // SAFETY: descriptor is live; encoded and size are valid out parameters.
    assert_ne!(
        unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor,
                SDDL_REVISION_1,
                DACL_SECURITY_INFORMATION,
                &mut encoded,
                &mut size,
            )
        },
        0
    );
    let _encoded = LocalMemory(encoded.cast());
    // SAFETY: Win32 provided a writable UTF-16 allocation of size code units including NUL.
    let sddl =
        unsafe { String::from_utf16_lossy(std::slice::from_raw_parts(encoded, size as usize)) };
    let account = if sid == "S-1-5-18" { "SY" } else { &sid };
    // The kernel expands GENERIC_ALL to FILE_ALL_ACCESS on this file object.
    let expected = format!("D:P(A;;FA;;;SY)(A;;FA;;;{account})");
    assert!(
        sddl.trim_end_matches('\0') == expected,
        "unexpected pipe ACL trustees or permissions"
    );
}
