//! A WebSocket over WinHTTP, which is part of Windows (no new crate): the
//! line live words stream on (`services/notes_live.rs`). Sends and receives
//! may come from two threads at once. The Mac's is `mac/services/ws.rs`,
//! with the same small API.
//!
//! WinHTTP and not WinRT's socket: the speech service ends a stream with an EMPTY text
//! message, and WinHTTP sends one as asked.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::GetLastError;
use windows::Win32::Networking::WinHttp::*;

/// Resolve, connect, send: a live service answers within these.
const CONNECT_MS: i32 = 8_000;
/// A receive waits this long; the worker's own watchdog notices a quiet
/// line sooner (`notes_live::QUIET_S`), since the system's doesn't always.
const RECEIVE_MS: i32 = 30_000;

struct Handles {
    session: usize,
    conn: usize,
    ws: usize,
    closed: AtomicBool,
}

impl Drop for Handles {
    fn drop(&mut self) {
        for h in [self.ws, self.conn, self.session] {
            if h != 0 {
                unsafe {
                    let _ = WinHttpCloseHandle(h as *mut _);
                }
            }
        }
    }
}

/// One line. Clones share it: the reader keeps a clone, and the handles are
/// closed only when the last clone goes, never under a reader still in them
/// (a closed handle's number is soon another line's, and a late reader
/// would take that line's words).
#[derive(Clone)]
pub struct Socket(Arc<Handles>);

fn last(what: &str) -> String {
    format!("{what}: {}", unsafe { GetLastError() }.0)
}

impl Socket {
    /// Open `path` on `host` with the key in the Authorization header.
    /// Blocks until the line is open or refused: on a worker thread only.
    pub fn connect(host: &str, port: u16, tls: bool, path: &str, bearer: &str, user_agent: &str) -> Result<Socket, String> {
        unsafe {
            let session = WinHttpOpen(&HSTRING::from(user_agent), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0);
            if session.is_null() {
                return Err(last("open"));
            }
            let mut h = Handles { session: session as usize, conn: 0, ws: 0, closed: AtomicBool::new(false) };
            WinHttpSetTimeouts(session, CONNECT_MS, CONNECT_MS, CONNECT_MS, RECEIVE_MS).map_err(|e| e.to_string())?;
            let conn = WinHttpConnect(session, &HSTRING::from(host), port, 0);
            if conn.is_null() {
                return Err(last("connect"));
            }
            h.conn = conn as usize;
            let flags = if tls { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
            let req = WinHttpOpenRequest(conn, &HSTRING::from("GET"), &HSTRING::from(path), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags);
            if req.is_null() {
                return Err(last("request"));
            }
            let r = (|| {
                WinHttpSetOption(Some(req as *const _), WINHTTP_OPTION_UPGRADE_TO_WEB_SOCKET, None).map_err(|e| format!("upgrade option: {e}"))?;
                let head: Vec<u16> = format!("Authorization: Bearer {bearer}").encode_utf16().collect();
                WinHttpSendRequest(req, Some(&head), None, 0, 0, 0).map_err(|e| format!("send: {e}"))?;
                WinHttpReceiveResponse(req, std::ptr::null_mut()).map_err(|e| format!("response: {e}"))?;
                let (mut status, mut len) = (0u32, 4u32);
                WinHttpQueryHeaders(req, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(), Some(&mut status as *mut u32 as *mut _), &mut len, std::ptr::null_mut())
                    .map_err(|e| format!("status: {e}"))?;
                if status != 101 {
                    return Err(format!("status {status}"));
                }
                let ws = WinHttpWebSocketCompleteUpgrade(req as *const _, 0);
                if ws.is_null() {
                    Err(last("upgrade"))
                } else {
                    Ok(ws as usize)
                }
            })();
            let _ = WinHttpCloseHandle(req);
            h.ws = r?;
            Ok(Socket(Arc::new(h)))
        }
    }

    fn send(&self, kind: WINHTTP_WEB_SOCKET_BUFFER_TYPE, b: &[u8]) -> Result<(), String> {
        if self.0.closed.load(Ordering::SeqCst) {
            return Err("closed".into());
        }
        let r = unsafe { WinHttpWebSocketSend(self.0.ws as *const _, kind, (!b.is_empty()).then_some(b)) };
        if r == 0 {
            Ok(())
        } else {
            Err(format!("send {r}"))
        }
    }

    pub fn binary(&self, b: &[u8]) -> Result<(), String> {
        self.send(WINHTTP_WEB_SOCKET_BINARY_MESSAGE_BUFFER_TYPE, b)
    }

    /// A text message; an empty one too (the end of a stream).
    pub fn text(&self, s: &str) -> Result<(), String> {
        self.send(WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE, s.as_bytes())
    }

    /// The next whole text message; None once the other side closed.
    pub fn receive(&self) -> Result<Option<String>, String> {
        let (mut all, mut buf) = (Vec::new(), vec![0u8; 16 * 1024]);
        loop {
            if self.0.closed.load(Ordering::SeqCst) {
                return Err("closed".into());
            }
            let (mut n, mut kind) = (0u32, WINHTTP_WEB_SOCKET_BUFFER_TYPE(0));
            let r = unsafe { WinHttpWebSocketReceive(self.0.ws as *const _, buf.as_mut_ptr() as *mut _, buf.len() as u32, &mut n, &mut kind) };
            if r != 0 {
                return Err(format!("receive {r}"));
            }
            all.extend_from_slice(&buf[..n as usize]);
            if all.len() > 4 * 1024 * 1024 {
                return Err("message too big".into());
            }
            match kind {
                WINHTTP_WEB_SOCKET_CLOSE_BUFFER_TYPE => return Ok(None),
                WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE => return Ok(Some(String::from_utf8_lossy(&all).into_owned())),
                WINHTTP_WEB_SOCKET_BINARY_MESSAGE_BUFFER_TYPE => all.clear(),
                _ => {}
            }
        }
    }

    /// Say goodbye without waiting; a reader in `receive` comes out with an
    /// error. The handles stay until the last clone goes.
    pub fn close(&self) {
        if !self.0.closed.swap(true, Ordering::SeqCst) {
            unsafe {
                WinHttpWebSocketShutdown(self.0.ws as *const _, 1000, None, 0);
            }
        }
    }
}
