//! A WebSocket over URLSession, which is part of macOS (no new crate): the
//! line live words stream on (`services/notes_live.rs`), with the same small
//! API as Windows' (`services/ws.rs`).

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::AnyThread;
use objc2_foundation::{NSData, NSError, NSMutableURLRequest, NSString, NSURLSession, NSURLSessionConfiguration, NSURLSessionWebSocketCloseCode, NSURLSessionWebSocketMessage, NSURLSessionWebSocketTask, NSURL};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

/// A receive waits this long; the worker's own watchdog notices a quiet
/// line sooner (`notes_live::QUIET_S`).
const RECEIVE: Duration = Duration::from_secs(30);

struct Line {
    session: Retained<NSURLSession>,
    task: Retained<NSURLSessionWebSocketTask>,
    failed: Mutex<Option<String>>,
}

impl Drop for Line {
    fn drop(&mut self) {
        // A session lives until it is let go of.
        self.session.invalidateAndCancel();
    }
}

/// One line; clones share it (the reader keeps one).
#[derive(Clone)]
pub struct Socket(Arc<Line>);

// URLSession's objects may be used from any thread.
unsafe impl Send for Socket {}
unsafe impl Sync for Socket {}

impl Socket {
    /// Start opening `path` on `host` with the key in the Authorization
    /// header. macOS opens it in the background: a refusal shows at the
    /// first receive.
    pub fn connect(host: &str, port: u16, tls: bool, path: &str, bearer: &str, user_agent: &str) -> Result<Socket, String> {
        let url = format!("{}://{host}:{port}{path}", if tls { "wss" } else { "ws" });
        let nsurl = NSURL::URLWithString(&NSString::from_str(&url)).ok_or("not a URL")?;
        let req = NSMutableURLRequest::requestWithURL(&nsurl);
        req.setValue_forHTTPHeaderField(Some(&NSString::from_str(&format!("Bearer {bearer}"))), &NSString::from_str("Authorization"));
        req.setValue_forHTTPHeaderField(Some(&NSString::from_str(user_agent)), &NSString::from_str("User-Agent"));
        let session = NSURLSession::sessionWithConfiguration(&NSURLSessionConfiguration::ephemeralSessionConfiguration());
        let task = session.webSocketTaskWithRequest(&req);
        task.resume();
        Ok(Socket(Arc::new(Line { session, task, failed: Mutex::new(None) })))
    }

    /// Handed to macOS, which sends in order. It never waits: when the
    /// other side closes at once, the completion may never be called. A
    /// failure shows at the next send.
    fn send(&self, m: &NSURLSessionWebSocketMessage) -> Result<(), String> {
        if let Some(e) = self.0.failed.lock().unwrap_or_else(|p| p.into_inner()).clone() {
            return Err(e);
        }
        let line = Arc::downgrade(&self.0);
        let done = RcBlock::new(move |e: *mut NSError| {
            if let (Some(e), Some(line)) = (unsafe { e.as_ref() }, line.upgrade()) {
                *line.failed.lock().unwrap_or_else(|p| p.into_inner()) = Some(e.localizedDescription().to_string());
            }
        });
        unsafe { self.0.task.sendMessage_completionHandler(m, &done) };
        Ok(())
    }

    pub fn binary(&self, b: &[u8]) -> Result<(), String> {
        self.send(&NSURLSessionWebSocketMessage::initWithData(NSURLSessionWebSocketMessage::alloc(), &NSData::with_bytes(b)))
    }

    /// A text message; an empty one too (the end of a stream).
    pub fn text(&self, s: &str) -> Result<(), String> {
        self.send(&NSURLSessionWebSocketMessage::initWithString(NSURLSessionWebSocketMessage::alloc(), &NSString::from_str(s)))
    }

    /// The next text message; None once the other side closed.
    pub fn receive(&self) -> Result<Option<String>, String> {
        let (tx, rx) = mpsc::channel();
        let got = RcBlock::new(move |m: *mut NSURLSessionWebSocketMessage, e: *mut NSError| {
            let r = match (unsafe { m.as_ref() }, unsafe { e.as_ref() }) {
                (Some(m), _) => Ok(Some(m.string().map(|s| s.to_string()).unwrap_or_default())),
                (None, Some(e)) => Err(e.localizedDescription().to_string()),
                (None, None) => Ok(None),
            };
            let _ = tx.send(r);
        });
        unsafe { self.0.task.receiveMessageWithCompletionHandler(&got) };
        rx.recv_timeout(RECEIVE).unwrap_or_else(|_| Err("receive timed out".into()))
    }

    pub fn close(&self) {
        self.0.task.cancelWithCloseCode_reason(NSURLSessionWebSocketCloseCode::NormalClosure, None);
    }
}
