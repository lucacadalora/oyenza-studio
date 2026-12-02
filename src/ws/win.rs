//! WebSocket over WinHTTP (part of Windows). Sends and receives may come
//! from two threads at once.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::GetLastError;
use windows::Win32::Networking::WinHttp::*;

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
                unsafe { let _ = WinHttpCloseHandle(h as *mut _); }
            }
        }
    }
}

#[derive(Clone)]
pub struct Socket(Arc<Handles>);

fn last(what: &str) -> String {
    format!("{what}: {}", unsafe { GetLastError() }.0)
}

impl Socket {
    pub fn connect(host: &str, port: u16, tls: bool, path: &str, bearer: &str) -> Result<Socket, String> {
        unsafe {
            let session = WinHttpOpen(w!("OyenzaStudio/proof"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0);
            if session.is_null() {
                return Err(last("open"));
            }
            let mut h = Handles { session: session as usize, conn: 0, ws: 0, closed: AtomicBool::new(false) };
            // Resolve, connect, send, receive: a live stream answers all the time.
            WinHttpSetTimeouts(session, 8000, 8000, 8000, 30000).map_err(|e| e.to_string())?;
            let conn = WinHttpConnect(session, &HSTRING::from(host), port, 0);
            if conn.is_null() {
                return Err(last("connect"));
            }
            h.conn = conn as usize;
            let req = WinHttpOpenRequest(conn, w!("GET"), &HSTRING::from(path), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), if tls { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) });
            if req.is_null() {
                return Err(last("request"));
            }
            let r = (|| {
                WinHttpSetOption(Some(req as *const _), WINHTTP_OPTION_UPGRADE_TO_WEB_SOCKET, None).map_err(|e| format!("upgrade option: {e}"))?;
                let head: Vec<u16> = format!("Authorization: Bearer {bearer}").encode_utf16().collect();
                WinHttpSendRequest(req, Some(&head), None, 0, 0, 0).map_err(|e| format!("send: {e}"))?;
                WinHttpReceiveResponse(req, std::ptr::null_mut()).map_err(|e| format!("response: {e}"))?;
                let (mut status, mut len) = (0u32, 4u32);
                WinHttpQueryHeaders(req, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(), Some(&mut status as *mut u32 as *mut _), &mut len, std::ptr::null_mut()).map_err(|e| format!("status: {e}"))?;
                if status != 101 {
                    return Err(format!("status {status}"));
                }
                let ws = WinHttpWebSocketCompleteUpgrade(req as *const _, 0);
                if ws.is_null() { Err(last("upgrade")) } else { Ok(ws as usize) }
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
        if r == 0 { Ok(()) } else { Err(format!("send {r}")) }
    }

    pub fn binary(&self, b: &[u8]) -> Result<(), String> {
        self.send(WINHTTP_WEB_SOCKET_BINARY_MESSAGE_BUFFER_TYPE, b)
    }

    pub fn text(&self, s: &str) -> Result<(), String> {
        self.send(WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE, s.as_bytes())
    }

    /// The next whole message; None once the other side closed.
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
            match kind {
                WINHTTP_WEB_SOCKET_CLOSE_BUFFER_TYPE => return Ok(None),
                WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE => return Ok(Some(String::from_utf8_lossy(&all).into_owned())),
                WINHTTP_WEB_SOCKET_BINARY_MESSAGE_BUFFER_TYPE => all.clear(),
                _ => {}
            }
        }
    }

    /// Say goodbye without waiting. The handles live until the reader is out
    /// of them too (the last clone gone): a closed handle's number is soon
    /// another stream's, and a late reader would take that stream's words.
    pub fn close(&self) {
        if !self.0.closed.swap(true, Ordering::SeqCst) {
            unsafe { WinHttpWebSocketShutdown(self.0.ws as *const _, 1000, None, 0); }
        }
    }
}
