//! Live words while a meeting is recorded (Meeting notes, Studio Pro, the
//! person's own switch): the recording's mixed 16 kHz track also streams
//! from this PC to the speech service, and the words come back as people talk. The
//! protocol is `poni_core::notes_live`; the line is `services/ws.rs`
//! (WinHTTP) or `mac/services/ws.rs` (URLSession). The Mac runs this file
//! as it is.
//!
//! Threads, only while a meeting with live words is recorded:
//! - `studio-notes-live`, the worker: takes the sound from the recording
//!   (a bounded channel: a slow network never holds the recording up; sound
//!   it can't take is counted as lost), sends it, reads the words, and
//!   opens a new line when one drops, starting where the final words end.
//! - `studio-notes-live-line`, one at a time: starts the meeting on the
//!   Oyenza server (the first line only), asks it for a single-use key,
//!   opens the line and reads it. The worker never waits on the network.
//!
//! The PC's Oyenza key is read on the line thread, as the hand-over reads it.
//! The speech service's key comes from the server for one stream and is
//! never kept or logged. At Stop the hand-over (`services/notes.rs`) ends the stream, and
//! the words go to the server instead of the audio when they are whole;
//! otherwise the meeting goes up as audio, as it always did.

use crate::services::http::{Client, Method, MtaGuard};
use crate::services::ws::Socket;
use poni_core::notes::{self, Lang};
use poni_core::notes_ask::{self as asking, Ask};
use poni_core::notes_live::{self as live, Got, Heard, Live, Off, Shown, State};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Chunks of sound waiting for the worker: ~40 s of 40 ms chunks (about
/// 1.3 MB at most), room for a stalled send.
const QUEUE: usize = 1024;
const CALL_TIMEOUT: Duration = Duration::from_secs(15);
/// How long Stop waits for the last words (the speech service needs about a second
/// after the empty message; a new line, if one is needed, a few more).
const END_WAIT: Duration = Duration::from_secs(15);
/// The sound sent again after a drop goes in pieces of this many samples.
const AGAIN_PIECE: usize = notes::RATE as usize / 5;
/// Waits before the next line, by the lines that failed in a row.
const BACKOFF_S: [u64; 4] = [0, 1, 3, 6];
/// How long the worker sleeps between looks when nothing comes (a quiet
/// line, the end's deadline).
const TICK: Duration = Duration::from_millis(250);
/// How long a question waits for its answer (the writer reads the whole
/// meeting so far: a few seconds, more for a long one).
const ASK_TIMEOUT: Duration = Duration::from_secs(60);

enum In {
    Audio(Vec<i16>),
    End,
    Abandon,
    /// A question about the meeting so far (empty: catch me up).
    Ask(String),
    /// From line `n`: the meeting's id on the Oyenza server (the first
    /// line), and whether it is translated (asked for, and the server takes it).
    Meeting(u32, String, bool),
    Opened(u32, Socket, u32, String),
    Message(u32, String),
    /// Line `n` is gone, or never opened: why, and whether to stop for this meeting.
    Dead(u32, String, Option<Off>),
}

/// The self-test's and tests' own server and key, and how long a quiet line
/// may stay quiet.
#[derive(Clone)]
pub struct Setup {
    pub api: Option<(String, String)>,
    pub lang: Lang,
    /// Live translation: asked of the server with the meeting, and of the
    /// speech service on every line once the server says it takes it.
    pub translate: Option<notes::Translate>,
    pub quiet: Duration,
}

impl Setup {
    pub fn new(api: Option<(String, String)>, lang: Lang, translate: Option<notes::Translate>) -> Setup {
        Setup { api, lang, translate, quiet: Duration::from_secs_f64(live::QUIET_S) }
    }
}

/// What the page shows, from the worker.
#[derive(Default)]
struct Board {
    state: State,
    shown: Shown,
    changes: u64,
    /// The question asked last and where it stands. `ask_n` counts the
    /// questions (and the answers closed): an answer that comes after a
    /// newer one, or after its own was closed, is dropped.
    ask: Ask,
    ask_n: u64,
    ask_changes: u64,
}

/// The sound's way in, for the recording thread.
#[derive(Clone)]
pub struct Feed {
    tx: SyncSender<In>,
    skipped: Arc<AtomicU64>,
}

impl Feed {
    /// Never waits: when the worker is behind, the sound is counted as lost.
    pub fn push(&self, pcm: &[i16]) {
        if pcm.is_empty() {
            return;
        }
        if let Err(TrySendError::Full(_)) = self.tx.try_send(In::Audio(pcm.to_vec())) {
            self.skipped.fetch_add(pcm.len() as u64, Ordering::Relaxed);
        }
    }
}

/// Live words for one meeting.
pub struct LiveWords {
    tx: SyncSender<In>,
    skipped: Arc<AtomicU64>,
    abandon: Arc<AtomicBool>,
    board: Arc<Mutex<Board>>,
    seen: u64,
    ask_seen: u64,
    thread: Option<JoinHandle<Option<Heard>>>,
}

impl LiveWords {
    pub fn start(setup: Setup) -> Option<LiveWords> {
        let (tx, rx) = sync_channel(QUEUE);
        let skipped = Arc::new(AtomicU64::new(0));
        let abandon = Arc::new(AtomicBool::new(false));
        let board = Arc::new(Mutex::new(Board::default()));
        let w = Worker { setup, rx, tx: tx.clone(), skipped: skipped.clone(), abandon: abandon.clone(), board: board.clone(), live: Live::default(), id: None, line: 1, sock: None };
        let thread = std::thread::Builder::new().name("studio-notes-live".into()).spawn(move || w.run());
        match thread {
            Ok(t) => Some(LiveWords { tx, skipped, abandon, board, seen: 0, ask_seen: 0, thread: Some(t) }),
            Err(_) => {
                crate::pwarn!("notes: no thread for live words");
                None
            }
        }
    }

    pub fn feed(&self) -> Feed {
        Feed { tx: self.tx.clone(), skipped: self.skipped.clone() }
    }

    /// Where the live words stand, and the words, when either changed since
    /// the last look.
    pub fn changed(&mut self) -> Option<(State, Shown)> {
        let b = self.board.lock().unwrap_or_else(|p| p.into_inner());
        (b.changes != self.seen).then(|| {
            self.seen = b.changes;
            (b.state, b.shown.clone())
        })
    }

    /// Ask Oyen about the meeting so far (nothing: catch me up). The answer
    /// comes through `asked`. False when live words are over for this meeting.
    pub fn ask(&self, question: &str) -> bool {
        self.tx.try_send(In::Ask(asking::tidy(question))).is_ok()
    }

    /// Back to the words: an answer still on its way is dropped.
    pub fn ask_close(&self) {
        let mut b = self.board.lock().unwrap_or_else(|p| p.into_inner());
        (b.ask, b.ask_n, b.ask_changes) = (Ask::None, b.ask_n + 1, b.ask_changes + 1);
    }

    /// Where the question stands, when that changed since the last look.
    pub fn asked(&mut self) -> Option<Ask> {
        let b = self.board.lock().unwrap_or_else(|p| p.into_inner());
        (b.ask_changes != self.ask_seen).then(|| {
            self.ask_seen = b.ask_changes;
            b.ask.clone()
        })
    }

    /// The meeting is over: the last words, and the meeting heard live (on
    /// the hand-over's thread: this waits up to `END_WAIT`). None when live
    /// words never got going or stopped for good on the way.
    pub fn finish(mut self) -> Option<Heard> {
        let _ = self.tx.send(In::End);
        self.thread.take().and_then(|t| t.join().ok()).flatten()
    }
}

impl Drop for LiveWords {
    /// Thrown away (the add-on switched off, the app closing): the worker
    /// closes the line and lets the server's meeting go, on its own time.
    fn drop(&mut self) {
        if self.thread.is_some() {
            self.abandon.store(true, Ordering::SeqCst);
            let _ = self.tx.try_send(In::Abandon);
        }
    }
}

fn bytes(pcm: &[i16]) -> Vec<u8> {
    pcm.iter().flat_map(|s| s.to_le_bytes()).collect()
}

struct Worker {
    setup: Setup,
    rx: Receiver<In>,
    tx: SyncSender<In>,
    skipped: Arc<AtomicU64>,
    abandon: Arc<AtomicBool>,
    board: Arc<Mutex<Board>>,
    live: Live,
    id: Option<String>,
    /// The line now, or the next one once it ended (counted from 1): word
    /// from an ended line is never counted again. Its socket once open.
    line: u32,
    sock: Option<Socket>,
}

impl Worker {
    fn show(&self, state: State) {
        let mut b = self.board.lock().unwrap_or_else(|p| p.into_inner());
        b.state = state;
        b.shown = self.live.shown();
        // Asked for, and the server said no: plain words, and the page says so.
        b.shown.untranslated = self.setup.translate.is_some() && self.id.is_some() && !self.live.translating;
        b.changes += 1;
    }

    fn run(mut self) -> Option<Heard> {
        let _com = MtaGuard::new();
        let mut state = State::Connecting;
        self.show(state);
        let mut failed = 0u32;
        // The next line opens at this moment (None: one is on its way or open).
        let mut next_line = Some(Instant::now());
        let mut ended: Option<Instant> = None;
        let mut asked_end = false;
        let mut finished = false;
        let mut heard_from = Instant::now();
        let mut shown_changes = self.live.changes;
        let off = loop {
            if self.abandon.load(Ordering::SeqCst) {
                break None;
            }
            if next_line.is_some_and(|t| Instant::now() >= t) {
                next_line = None;
                self.open_line();
            }
            if let (Some(s), Some(_), false) = (&self.sock, ended, asked_end) {
                asked_end = true;
                let _ = s.text("");
            }
            let mut dead: Option<(String, Option<Off>)> = None;
            match self.rx.recv_timeout(TICK) {
                Ok(In::Audio(pcm)) => {
                    let lost = self.skipped.swap(0, Ordering::Relaxed);
                    if lost > 0 {
                        self.live.skipped(lost);
                    }
                    self.live.heard(&pcm);
                    if let Some(s) = &self.sock {
                        if let Err(e) = s.binary(&bytes(&pcm)) {
                            dead = Some((e, None));
                        }
                    }
                }
                Ok(In::End) => {
                    ended = Some(Instant::now());
                    // Between lines with nothing waiting: the words are all there.
                    if self.sock.is_none() && self.live.waiting_ms() < 300 && next_line.is_some() {
                        finished = true;
                        break None;
                    }
                }
                Ok(In::Abandon) => break None,
                Ok(In::Ask(q)) => self.ask(q),
                // The same meeting whichever line started it.
                Ok(In::Meeting(_, id, translating)) => {
                    self.id = Some(id);
                    self.live.translating = translating;
                }
                Ok(In::Opened(n, sock, max_secs, model)) if n == self.line => {
                    crate::pinfo!("notes: live line {n} open ({} min at most)", max_secs / 60);
                    let again = self.live.again();
                    let translate = self.setup.translate.filter(|_| self.live.translating);
                    let sent = sock.text(&live::start_message(&model, self.setup.lang, translate)).and_then(|()| again.chunks(AGAIN_PIECE).try_for_each(|c| sock.binary(&bytes(c))));
                    heard_from = Instant::now();
                    asked_end = false;
                    match sent {
                        Ok(()) => self.sock = Some(sock),
                        Err(e) => {
                            sock.close();
                            dead = Some((e, None));
                        }
                    }
                }
                Ok(In::Message(n, m)) if n == self.line => {
                    heard_from = Instant::now();
                    match self.live.take(&m) {
                        Got::Words { finished: f, .. } => {
                            failed = 0;
                            if state != State::On {
                                state = State::On;
                                self.show(state);
                            }
                            if f && ended.is_some() {
                                finished = true;
                                break None;
                            }
                        }
                        Got::Error { code, kind } => dead = Some((format!("refused {code} {kind}"), None)),
                        Got::Unreadable => {}
                    }
                }
                Ok(In::Dead(n, why, off)) if n == self.line => dead = Some((why, off)),
                // An ended line's last words: its sound is sent again on the next one.
                Ok(In::Opened(_, sock, ..)) => sock.close(),
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break None,
            }
            if dead.is_none() && self.sock.is_some() && heard_from.elapsed() > self.setup.quiet {
                dead = Some((format!("quiet for {} s", self.setup.quiet.as_secs()), None));
            }
            if let Some((why, off)) = dead {
                if let Some(s) = self.sock.take() {
                    s.close();
                }
                crate::pinfo!("notes: live line {} ended ({why})", self.line);
                self.line += 1;
                if let Some(off) = off {
                    break Some(off);
                }
                failed += 1;
                if failed >= live::MAX_FAILED_STREAMS {
                    break Some(Off::GaveUp);
                }
                state = State::Again;
                self.show(state);
                next_line = Some(Instant::now() + Duration::from_secs(BACKOFF_S[(failed as usize).min(BACKOFF_S.len() - 1)]));
            }
            if ended.is_some_and(|t| t.elapsed() > END_WAIT) {
                crate::pwarn!("notes: the live words' end didn't come");
                break None;
            }
            if self.live.changes != shown_changes {
                shown_changes = self.live.changes;
                self.show(state);
            }
        };
        if let Some(s) = self.sock.take() {
            s.close();
        }
        let abandoned = self.abandon.load(Ordering::SeqCst);
        if let Some(off) = off {
            crate::pwarn!("notes: live words off for this meeting ({off:?}); the recording goes on");
            self.show(State::Off(off));
        }
        let lost = self.skipped.swap(0, Ordering::Relaxed);
        if lost > 0 {
            self.live.skipped(lost);
        }
        let id = self.id.take()?;
        let whole = live::whole(finished, self.live.lost_ms);
        if abandoned || off.is_some() {
            // Nothing to hand over from here: the server's meeting goes, and its stream with it.
            self.forget(&id);
            return None;
        }
        // Stop came while the line was still opening: whatever is still on its way ends the meeting's stream at the hand-over.
        if ended.is_none() {
            // The channel closed without Stop (the app's side is gone).
            self.forget(&id);
            return None;
        }
        crate::pinfo!("notes: heard live, {} line(s), {} ms lost, {}", self.live.lines().len(), self.live.lost_ms, if whole { "whole" } else { "not whole" });
        Some(Heard { id, lines: self.live.lines(), whole, lost_ms: self.live.lost_ms })
    }

    /// The next line, on its own thread: the meeting (the first time), a
    /// key, the socket, then its words until it ends.
    fn open_line(&self) {
        let (n, tx, setup, id) = (self.line, self.tx.clone(), self.setup.clone(), self.id.clone());
        let spawned = std::thread::Builder::new().name("studio-notes-live-line".into()).spawn(move || {
            let _com = MtaGuard::new();
            let dead = |why: String, off: Option<Off>| {
                let _ = tx.send(In::Dead(n, why, off));
            };
            let Ok(client) = Client::uncached(crate::services::notes::USER_AGENT) else { return dead("no HTTP client".into(), None) };
            let Some(token) = crate::services::notes::oyenza_key(&setup.api) else { return dead("signed out".into(), Some(Off::NotAllowed)) };
            let auth = format!("Bearer {token}");
            let headers = [("Authorization", auth.as_str())];
            let base = setup.api.as_ref().map_or(notes::BASE.to_string(), |a| a.0.clone());
            let id = match id {
                Some(id) => id,
                None => match client.send(Method::Post, &notes::start_url(&base), &headers, Some(&notes::start_body(setup.lang, setup.translate)), CALL_TIMEOUT) {
                    Ok(r) if (200..300).contains(&r.status) => {
                        let (Some(id), offer) = (notes::parse_started(&r.body), live::parse_offer(&r.body)) else { return dead("unreadable start".into(), None) };
                        let translating = setup.translate.is_some() && offer.is_some_and(|o| o.translate);
                        if tx.send(In::Meeting(n, id.clone(), translating)).is_err() {
                            return;
                        }
                        match offer {
                            None => return dead("not offered".into(), Some(Off::NotOffered)),
                            Some(o) if o.left_min == 0 => return dead("no minutes left".into(), Some(Off::Cap)),
                            Some(_) => id,
                        }
                    }
                    Ok(r) => {
                        let off = match notes::problem(r.status, &r.body, None) {
                            notes::Problem::SignedOut | notes::Problem::ProRequired => Some(Off::NotAllowed),
                            notes::Problem::Paused => Some(Off::NotOffered),
                            notes::Problem::DailyCap => Some(Off::Cap),
                            _ => None,
                        };
                        return dead(format!("start {}", r.status), off);
                    }
                    Err(_) => return dead("start: no answer".into(), None),
                },
            };
            let key = match client.send(Method::Post, &live::key_url(&base, &id), &headers, Some("{}"), CALL_TIMEOUT) {
                Ok(r) if (200..300).contains(&r.status) => match live::parse_key(&r.body) {
                    Some(k) => k,
                    None => return dead("unreadable key".into(), None),
                },
                Ok(r) => return dead(format!("key {}", r.status), live::key_refused(r.status, &r.body)),
                Err(_) => return dead("key: no answer".into(), None),
            };
            let Some(at) = live::parse_endpoint(&key.url) else { return dead("not a stream address".into(), Some(Off::GaveUp)) };
            let sock = match Socket::connect(&at.host, at.port, at.tls, &at.path, &key.key, crate::services::notes::USER_AGENT) {
                Ok(s) => s,
                Err(e) => return dead(format!("connect: {e}"), None),
            };
            // The words are read from the moment the line opens: a refusal can come before the first send ends.
            if tx.send(In::Opened(n, sock.clone(), key.max_secs, key.model)).is_err() {
                sock.close();
                return;
            }
            loop {
                match sock.receive() {
                    Ok(Some(m)) => {
                        if tx.send(In::Message(n, m)).is_err() {
                            sock.close();
                            return;
                        }
                    }
                    Ok(None) => return dead("closed".into(), None),
                    Err(e) => return dead(e, None),
                }
            }
        });
        if spawned.is_err() {
            let _ = self.tx.try_send(In::Dead(self.line, "no thread".into(), None));
        }
    }

    /// A question about the meeting so far, on a thread of its own
    /// (`studio-notes-ask`, for the one call): the final words up to now
    /// go to the Oyenza server with it, and the answer lands on the board.
    /// The line and the recording are never held up.
    fn ask(&self, question: String) {
        let lines = self.live.lines();
        let secs = self.live.heard_ms() as f64 / 1000.0;
        let id = self.id.clone().filter(|_| !lines.is_empty());
        let n = {
            let mut b = self.board.lock().unwrap_or_else(|p| p.into_inner());
            b.ask = match id {
                Some(_) => Ask::Waiting { question: question.clone() },
                None => Ask::Failed { question: question.clone(), why: asking::Problem::NoWords },
            };
            (b.ask_n, b.ask_changes) = (b.ask_n + 1, b.ask_changes + 1);
            b.ask_n
        };
        let Some(id) = id else { return };
        let (setup, board, q) = (self.setup.clone(), self.board.clone(), question.clone());
        let land = move |board: &Mutex<Board>, got: Result<Vec<String>, asking::Problem>| {
            let mut b = board.lock().unwrap_or_else(|p| p.into_inner());
            if b.ask_n == n {
                b.ask = match got {
                    Ok(lines) => Ask::Answer { question: question.clone(), lines, at: secs },
                    Err(why) => Ask::Failed { question: question.clone(), why },
                };
                b.ask_changes += 1;
            }
        };
        let (board2, land2) = (board.clone(), land.clone());
        let spawned = std::thread::Builder::new().name("studio-notes-ask".into()).spawn(move || {
            let _com = MtaGuard::new();
            let got = (|| {
                let client = Client::uncached(crate::services::notes::USER_AGENT).map_err(|_| asking::Problem::Failed)?;
                let token = crate::services::notes::oyenza_key(&setup.api).ok_or(asking::Problem::NotOffered)?;
                let auth = format!("Bearer {token}");
                let base = setup.api.as_ref().map_or(notes::BASE.to_string(), |a| a.0.clone());
                match client.send(Method::Post, &asking::ask_url(&base, &id), &[("Authorization", auth.as_str())], Some(&asking::ask_body(&q, secs, &lines)), ASK_TIMEOUT) {
                    Ok(r) if (200..300).contains(&r.status) => asking::parse_answer(&r.body).ok_or(asking::Problem::Failed),
                    Ok(r) => Err(asking::problem(r.status, &r.body)),
                    Err(_) => Err(asking::Problem::Offline),
                }
            })();
            // Lengths only: what was asked and answered is the person's.
            crate::pinfo!("notes: asked about {:.0} s of meeting ({})", secs, match &got {
                Ok(l) => format!("{} line(s) back", l.len()),
                Err(p) => format!("{p:?}"),
            });
            land(&board, got);
        });
        if spawned.is_err() {
            land2(&board2, Err(asking::Problem::Failed));
        }
    }

    /// Let the server's meeting go (it ends the stream's count there).
    fn forget(&self, id: &str) {
        let Ok(client) = Client::uncached(crate::services::notes::USER_AGENT) else { return };
        let Some(token) = crate::services::notes::oyenza_key(&self.setup.api) else { return };
        let auth = format!("Bearer {token}");
        let base = self.setup.api.as_ref().map_or(notes::BASE.to_string(), |a| a.0.clone());
        let _ = client.send(Method::Delete, &notes::view_url(&base, id), &[("Authorization", auth.as_str())], None, CALL_TIMEOUT);
    }
}

#[cfg(test)]
#[path = "notes_live_tests.rs"]
mod tests;
