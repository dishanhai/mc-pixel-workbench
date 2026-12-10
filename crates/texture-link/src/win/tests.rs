use super::*;
use serde_json::json;
use std::{
    io::{BufRead, BufReader as StdBufReader},
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::Security::{
    Authorization::{GetSecurityInfo, SE_FILE_OBJECT},
    EqualSid, GetAce, GetSecurityDescriptorControl, GetSecurityDescriptorDacl, ACCESS_ALLOWED_ACE,
    ACL, DACL_SECURITY_INFORMATION, SE_DACL_PROTECTED,
};
use windows_sys::Win32::Storage::FileSystem::FILE_ALL_ACCESS;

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

// Only wait for the previous connection to release the one listener slot.
// Once acquired, malformed test traffic is sent exactly once.
async fn open_test_client(endpoint: &str) -> NamedPipeClient {
    timeout(OPEN_WAIT, async {
        loop {
            match connect_at(endpoint) {
                Err(error) if error.code == "DESKTOP_LINK_BUSY" => {
                    tokio::time::sleep(Duration::from_millis(15)).await;
                }
                ready => break ready.unwrap(),
            }
        }
    })
    .await
    .expect("listener did not make a test connection available")
}

async fn raw_result(endpoint: &str, bytes: &[u8]) -> ReplyBody {
    let mut pipe = open_test_client(endpoint).await;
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
        let mut idle = open_test_client(addr).await;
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
    let expected_sddl: Vec<u16> = format!("D:P(A;;GA;;;SY)(A;;GA;;;{sid})")
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let mut expected_descriptor = null_mut();
    // SAFETY: expected_sddl is NUL-terminated and the output is valid.
    assert_ne!(
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                expected_sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut expected_descriptor,
                null_mut(),
            )
        },
        0
    );
    let _expected_descriptor = LocalMemory(expected_descriptor);

    // Compare trustees as binary SIDs rather than their SDDL spellings: Windows
    // can format the current runner's SID as an alias and reorder equivalent ACEs.
    // SAFETY: these descriptors and their DACL/ACE storage are live until the test ends.
    unsafe {
        let mut control = 0;
        let mut revision = 0;
        assert_ne!(
            GetSecurityDescriptorControl(descriptor, &mut control, &mut revision),
            0
        );
        assert_ne!(control & SE_DACL_PROTECTED, 0);
        let read_dacl = |descriptor| {
            let mut present = 0;
            let mut defaulted = 0;
            let mut acl: *mut ACL = null_mut();
            assert_ne!(
                GetSecurityDescriptorDacl(descriptor, &mut present, &mut acl, &mut defaulted),
                0
            );
            assert_ne!(present, 0);
            assert!(!acl.is_null());
            acl
        };
        let actual = read_dacl(descriptor);
        let expected = read_dacl(expected_descriptor);
        assert_eq!((*actual).AceCount, 2);
        assert_eq!((*expected).AceCount, 2);
        let read_ace = |acl: *mut ACL, index| {
            let mut ace = null_mut();
            assert_ne!(GetAce(acl, index, &mut ace), 0);
            assert!(!ace.is_null());
            ace.cast::<ACCESS_ALLOWED_ACE>()
        };
        let mut seen = [false; 2];
        for index in 0..2 {
            let actual_ace = read_ace(actual, index);
            assert_eq!(
                u32::from((*actual_ace).Header.AceType),
                0 // ACCESS_ALLOWED_ACE_TYPE
            );
            assert_eq!((*actual_ace).Header.AceFlags, 0);
            assert_eq!((*actual_ace).Mask, FILE_ALL_ACCESS);
            let trustee = std::ptr::addr_of_mut!((*actual_ace).SidStart).cast();
            let matched = (0..2).find(|&candidate| {
                let expected_ace = read_ace(expected, candidate as u32);
                !seen[candidate]
                    && EqualSid(
                        trustee,
                        std::ptr::addr_of_mut!((*expected_ace).SidStart).cast(),
                    ) != 0
            });
            seen[matched.expect("unexpected pipe ACL trustee")] = true;
        }
        assert!(seen.into_iter().all(|match_found| match_found));
    }
}
