use std::{
    ffi::c_void,
    future::Future,
    io::{self, Write},
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr::null_mut,
    time::Duration,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    net::windows::named_pipe::{ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions},
    runtime::Handle,
    time::timeout,
};
use windows_sys::Win32::{
    Foundation::{
        LocalFree, ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_NO_DATA, ERROR_PATH_NOT_FOUND,
        ERROR_PIPE_BUSY, ERROR_PIPE_NOT_CONNECTED, HANDLE,
    },
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            SDDL_REVISION_1,
        },
        GetTokenInformation, TokenUser, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
    },
    Storage::FileSystem::SECURITY_IDENTIFICATION,
    System::{
        Pipes::GetNamedPipeServerProcessId,
        Threading::{
            GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
        },
    },
};

use crate::{
    DesktopServer, LinkError, Method, Request, Result, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES,
    WIRE_VERSION,
};

const FRAME_TIMEOUT: Duration = Duration::from_secs(3);
const HANDLER_TIMEOUT: Duration = Duration::from_secs(8);
const CLIENT_TIMEOUT: Duration = Duration::from_secs(15);
const ACK_TIMEOUT: Duration = Duration::from_secs(1);
const OPEN_WAIT: Duration = Duration::from_millis(350);
const ACK: u8 = 6;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Envelope {
    version: u16,
    request: Request,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    version: u16,
    body: ReplyBody,
}

#[derive(Serialize, Deserialize)]
#[serde(
    tag = "status",
    content = "data",
    rename_all = "camelCase",
    deny_unknown_fields
)]
enum ReplyBody {
    Ok(Value),
    Error(LinkError),
}

fn link_timeout() -> LinkError {
    LinkError::new(
        "LINK_TIMEOUT",
        "The desktop link timed out. Check the current proposal state before trying again.",
    )
}

fn io_error() -> LinkError {
    LinkError::new(
        "LINK_IO",
        "The local desktop pipe could not complete the request.",
    )
}

fn identity_error() -> LinkError {
    LinkError::new(
        "UNVERIFIED_DESKTOP",
        "Could not verify the desktop pipe belongs to your Windows user. No request was sent.",
    )
}

fn protocol_error() -> LinkError {
    LinkError::new(
        "PROTOCOL_MISMATCH",
        "Update the desktop and CLI to the same link protocol.",
    )
}

pub(super) fn workspace_key(root: &Path) -> Result<String> {
    let root = root
        .canonicalize()
        .ok()
        .filter(|path| path.is_dir())
        .ok_or_else(|| {
            LinkError::new(
                "INVALID_WORKSPACE",
                "Choose an existing local workspace directory.",
            )
        })?;
    let mut hash = Sha256::new();
    hash.update(b"mc-pixel-workbench workspace v1\0");
    for unit in root.as_os_str().encode_wide() {
        hash.update(unit.to_le_bytes());
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn checked(request: &Request) -> Result<()> {
    if !request.params.is_object()
        || request.workspace_key.len() != 64
        || !request
            .workspace_key
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    {
        return Err(LinkError::new(
            "INVALID_REQUEST",
            "Invalid workspace fingerprint or tool parameters.",
        ));
    }
    Ok(())
}

struct LocalMemory(*mut c_void);

impl Drop for LocalMemory {
    fn drop(&mut self) {
        // SAFETY: only LocalAlloc-based, non-null pointers returned by Win32 are stored here.
        unsafe { LocalFree(self.0) };
    }
}

fn process_sid(process: HANDLE) -> Result<String> {
    let mut token = null_mut();
    // SAFETY: process is a live current-process pseudo-handle or an owned process handle;
    // token is valid out storage.
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return Err(identity_error());
    }
    // SAFETY: success transfers ownership of the opened token handle.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut size = 0;
    // SAFETY: the documented null/zero call obtains the required byte length.
    unsafe { GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut size) };
    if !(size_of::<TOKEN_USER>()..=4096).contains(&(size as usize)) {
        return Err(identity_error());
    }
    let mut storage = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
    // SAFETY: storage is pointer-aligned and holds at least size writable bytes.
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            storage.as_mut_ptr().cast(),
            size,
            &mut size,
        )
    } == 0
    {
        return Err(identity_error());
    }
    let mut sid_string = null_mut();
    // SAFETY: TOKEN_USER was populated by Win32; its SID pointer is valid until storage is dropped.
    if unsafe {
        let user = &*storage.as_ptr().cast::<TOKEN_USER>();
        ConvertSidToStringSidW(user.User.Sid, &mut sid_string)
    } == 0
    {
        return Err(identity_error());
    }
    let _string = LocalMemory(sid_string.cast());
    // SAFETY: Win32 returns a NUL-terminated UTF-16 string allocated with LocalAlloc.
    let sid = unsafe {
        let mut len = 0;
        while *sid_string.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(sid_string, len))
    };
    Ok(sid)
}

fn current_sid() -> Result<String> {
    // SAFETY: GetCurrentProcess returns a valid pseudo-handle; it is never closed here.
    process_sid(unsafe { GetCurrentProcess() })
}

fn pipe_name(sid: &str) -> String {
    format!(r"\\.\pipe\mc-pixel-workbench-link-v{WIRE_VERSION}-{sid}")
}

fn pipe_attributes(sid: &str) -> Result<(SECURITY_ATTRIBUTES, LocalMemory)> {
    // Protected DACL. Only the current TokenUser SID and LocalSystem get an ACE.
    let sddl: Vec<u16> = format!("D:P(A;;GA;;;SY)(A;;GA;;;{sid})")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut descriptor = null_mut();
    // SAFETY: sddl is NUL-terminated; the descriptor out pointer has proper storage.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        )
    } == 0
    {
        return Err(LinkError::new(
            "LINK_SECURITY",
            "Could not set a private desktop pipe ACL.",
        ));
    }
    Ok((
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        },
        LocalMemory(descriptor),
    ))
}

fn bind_at(sid: &str, endpoint: &str) -> Result<NamedPipeServer> {
    if Handle::try_current().is_err() {
        return Err(LinkError::new(
            "LINK_RUNTIME",
            "The desktop link needs an active I/O runtime.",
        ));
    }
    let (mut attributes, _descriptor) = pipe_attributes(sid)?;
    // SAFETY: security descriptor and SECURITY_ATTRIBUTES live until CreateNamedPipeW returns;
    // the kernel captures the descriptor and does not inherit the handle.
    unsafe {
        ServerOptions::new()
            .first_pipe_instance(true)
            .reject_remote_clients(true)
            .max_instances(1)
            .in_buffer_size(MAX_REQUEST_BYTES as u32)
            .out_buffer_size(64 * 1024)
            .create_with_security_attributes_raw(endpoint, (&mut attributes as *mut SECURITY_ATTRIBUTES).cast())
    }.map_err(|err| match err.raw_os_error().map(|e| e as u32) {
        Some(ERROR_ACCESS_DENIED | ERROR_PIPE_BUSY) => LinkError::new(
            "DESKTOP_LINK_BUSY",
            "A listener already owns this user's pipe, or Windows denied access. No second listener was created.",
        ),
        _ => io_error(),
    })
}

pub(super) fn bind() -> Result<DesktopServer> {
    let sid = current_sid()?;
    Ok(DesktopServer {
        pipe: bind_at(&sid, &pipe_name(&sid))?,
    })
}

fn verify_server(pipe: &NamedPipeClient, sid: &str) -> Result<()> {
    let mut pid = 0;
    // SAFETY: live named-pipe handle and valid PID out storage.
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid) } == 0 || pid == 0 {
        return Err(identity_error());
    }
    // SAFETY: asks only for the process access Windows requires to query a token.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return Err(identity_error());
    }
    // SAFETY: non-null OpenProcess result is an owned handle.
    let process = unsafe { OwnedHandle::from_raw_handle(process) };
    if process_sid(process.as_raw_handle())? != sid {
        return Err(identity_error());
    }
    Ok(())
}

struct BoundedBytes {
    body: Vec<u8>,
    limit: usize,
}

impl Write for BoundedBytes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit.saturating_sub(self.body.len()) {
            return Err(io::Error::other("link frame exceeds its byte limit"));
        }
        self.body.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn encode_frame<T: Serialize>(
    value: &T,
    limit: usize,
    limit_code: &'static str,
) -> Result<Vec<u8>> {
    let mut limited = BoundedBytes {
        body: Vec::new(),
        limit: limit - 1,
    };
    serde_json::to_writer(&mut limited, value).map_err(|_| {
        LinkError::new(
            limit_code,
            format!("Link frame exceeds the {limit}-byte limit."),
        )
    })?;
    limited.body.push(b'\n');
    Ok(limited.body)
}

async fn read_frame<T, R>(pipe: &mut R, limit: usize, wait: Duration) -> Result<T>
where
    T: serde::de::DeserializeOwned,
    R: AsyncRead + Unpin,
{
    let mut bytes = Vec::new();
    let mut reader = BufReader::new(pipe).take(limit as u64 + 1);
    timeout(wait, reader.read_until(b'\n', &mut bytes))
        .await
        .map_err(|_| link_timeout())?
        .map_err(|_| io_error())?;
    if bytes.len() > limit {
        return Err(LinkError::new(
            "FRAME_TOO_LARGE",
            format!("Link frame exceeds the {limit}-byte limit."),
        ));
    }
    if bytes.last() != Some(&b'\n') {
        return Err(LinkError::new(
            "INVALID_FRAME",
            "Expected one complete JSON line.",
        ));
    }
    serde_json::from_slice(&bytes)
        .map_err(|_| LinkError::new("INVALID_FRAME", "Invalid link JSON frame."))
}

async fn reply<W: AsyncWrite + AsyncRead + Unpin>(
    pipe: &mut W,
    result: Result<Value>,
) -> Result<()> {
    let envelope = Reply {
        version: WIRE_VERSION,
        body: match result {
            Ok(data) => ReplyBody::Ok(data),
            Err(error) => ReplyBody::Error(error),
        },
    };
    let bytes =
        encode_frame(&envelope, MAX_RESPONSE_BYTES, "RESPONSE_TOO_LARGE").or_else(|error| {
            encode_frame(
                &Reply {
                    version: WIRE_VERSION,
                    body: ReplyBody::Error(error),
                },
                MAX_RESPONSE_BYTES,
                "RESPONSE_TOO_LARGE",
            )
        })?;
    timeout(FRAME_TIMEOUT, pipe.write_all(&bytes))
        .await
        .map_err(|_| link_timeout())?
        .map_err(|_| io_error())?;
    // DisconnectNamedPipe discards unread output. Wait briefly for receipt before disconnecting.
    let mut ack = [0];
    let _ = timeout(ACK_TIMEOUT, pipe.read_exact(&mut ack)).await;
    Ok(())
}

pub(super) async fn run<H, F>(mut pipe: NamedPipeServer, handler: H) -> Result<()>
where
    H: Fn(Request) -> F + Send + Sync,
    F: Future<Output = Result<Value>> + Send,
{
    loop {
        if let Err(err) = pipe.connect().await {
            if err.raw_os_error().map(|e| e as u32) != Some(ERROR_NO_DATA) {
                return Err(io_error());
            }
        } else {
            let result = match read_frame::<Envelope, _>(
                &mut pipe,
                MAX_REQUEST_BYTES,
                FRAME_TIMEOUT,
            )
            .await
            {
                Ok(envelope) if envelope.version != WIRE_VERSION => Err(protocol_error()),
                Ok(envelope) => match checked(&envelope.request) {
                    Ok(()) => timeout(HANDLER_TIMEOUT, handler(envelope.request))
                        .await
                        .map_err(|_| link_timeout())
                        .and_then(|r| r),
                    Err(err) => Err(err),
                },
                Err(err) => Err(err),
            };
            // A broken or invalid connection is not a lost listener.
            let _ = reply(&mut pipe, result).await;
        }
        if let Err(err) = pipe.disconnect() {
            if !matches!(
                err.raw_os_error().map(|e| e as u32),
                Some(ERROR_PIPE_NOT_CONNECTED | ERROR_NO_DATA)
            ) {
                return Err(io_error());
            }
        }
    }
}

pub(super) async fn request(workspace_key: &str, method: Method, params: Value) -> Result<Value> {
    let sid = current_sid()?;
    exchange(
        &pipe_name(&sid),
        &sid,
        Request {
            workspace_key: workspace_key.to_owned(),
            method,
            params,
        },
    )
    .await
}

fn connect_at(endpoint: &str) -> Result<NamedPipeClient> {
    ClientOptions::new()
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(endpoint)
        .map_err(|err| match err.raw_os_error().map(|e| e as u32) {
            Some(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) => LinkError::new(
                "GUI_UNAVAILABLE",
                "No desktop link is listening. Open the desktop and enable access to the workspace.",
            ),
            Some(ERROR_PIPE_BUSY) => LinkError::new(
                "DESKTOP_LINK_BUSY", "The desktop link is handling another request. Try again when it finishes.",
            ),
            Some(ERROR_ACCESS_DENIED) => identity_error(),
            _ => io_error(),
        })
}

async fn exchange(endpoint: &str, sid: &str, request: Request) -> Result<Value> {
    checked(&request)?;
    let bytes = encode_frame(
        &Envelope {
            version: WIRE_VERSION,
            request,
        },
        MAX_REQUEST_BYTES,
        "REQUEST_TOO_LARGE",
    )?;
    // Windows can still report a busy instance while finishing the previous disconnect.
    // Retry only acquiring a handle, never a dispatched request.
    let mut pipe = timeout(OPEN_WAIT, async {
        loop {
            match connect_at(endpoint) {
                Err(err) if err.code == "DESKTOP_LINK_BUSY" => {
                    tokio::time::sleep(Duration::from_millis(15)).await;
                }
                ready => break ready,
            }
        }
    })
    .await
    .map_err(|_| {
        LinkError::new(
            "DESKTOP_LINK_BUSY",
            "The desktop link is handling another request. Try again when it finishes.",
        )
    })??;
    // Never send the workspace fingerprint, proposal or other tool data to an unverified endpoint.
    verify_server(&pipe, sid)?;
    timeout(FRAME_TIMEOUT, pipe.write_all(&bytes))
        .await
        .map_err(|_| link_timeout())?
        .map_err(|_| io_error())?;
    let result: Reply = read_frame(&mut pipe, MAX_RESPONSE_BYTES, CLIENT_TIMEOUT).await?;
    // Let the listener finish disconnecting before the next sequential request.
    let _ = timeout(ACK_TIMEOUT, async {
        pipe.write_all(&[ACK]).await?;
        pipe.read(&mut [0]).await
    })
    .await;
    if result.version != WIRE_VERSION {
        return Err(protocol_error());
    }
    match result.body {
        ReplyBody::Ok(value) => Ok(value),
        ReplyBody::Error(error) => Err(error),
    }
}

#[cfg(test)]
mod tests;
