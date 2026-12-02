//! WebSocket over URLSession (part of macOS), the same small API as Windows'.

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::AnyThread;
use objc2_foundation::{NSData, NSError, NSMutableURLRequest, NSString, NSURLSession, NSURLSessionConfiguration, NSURLSessionWebSocketCloseCode, NSURLSessionWebSocketMessage, NSURLSessionWebSocketTask, NSURL};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

#[derive(Clone)]
pub struct Socket {
    task: Retained<NSURLSessionWebSocketTask>,
    failed: Arc<Mutex<Option<String>>>,
}

impl Socket {
    pub fn connect(host: &str, port: u16, tls: bool, path: &str, bearer: &str) -> Result<Socket, String> {
        let url = format!("{}://{host}:{port}{path}", if tls { "wss" } else { "ws" });
        let nsurl = NSURL::URLWithString(&NSString::from_str(&url)).ok_or("not a URL")?;
        let req = NSMutableURLRequest::requestWithURL(&nsurl);
        req.setValue_forHTTPHeaderField(Some(&NSString::from_str(&format!("Bearer {bearer}"))), &NSString::from_str("Authorization"));
        let session = NSURLSession::sessionWithConfiguration(&NSURLSessionConfiguration::ephemeralSessionConfiguration());
        let task = session.webSocketTaskWithRequest(&req);
        task.resume();
        Ok(Socket { task, failed: Arc::default() })
    }

    /// Handed to macOS, which sends in order. It never waits: when the other
    /// side closes at once, the completion may never be called. A failure
    /// shows on the next send.
    fn send(&self, m: &NSURLSessionWebSocketMessage) -> Result<(), String> {
        if let Some(e) = self.failed.lock().unwrap().clone() {
            return Err(e);
        }
        let failed = self.failed.clone();
        let done = RcBlock::new(move |e: *mut NSError| {
            if let Some(e) = unsafe { e.as_ref() } {
                *failed.lock().unwrap() = Some(e.localizedDescription().to_string());
            }
        });
        unsafe { self.task.sendMessage_completionHandler(m, &done) };
        Ok(())
    }

    pub fn binary(&self, b: &[u8]) -> Result<(), String> {
        self.send(&NSURLSessionWebSocketMessage::initWithData(NSURLSessionWebSocketMessage::alloc(), &NSData::with_bytes(b)))
    }

    pub fn text(&self, s: &str) -> Result<(), String> {
        self.send(&NSURLSessionWebSocketMessage::initWithString(NSURLSessionWebSocketMessage::alloc(), &NSString::from_str(s)))
    }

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
        unsafe { self.task.receiveMessageWithCompletionHandler(&got) };
        rx.recv_timeout(Duration::from_secs(30)).unwrap_or_else(|_| Err("receive timed out".into()))
    }

    pub fn close(&self) {
        self.task.cancelWithCloseCode_reason(NSURLSessionWebSocketCloseCode::NormalClosure, None);
    }
}
