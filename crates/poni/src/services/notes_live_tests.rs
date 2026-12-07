//! Live words against a stand-in of this run's own on 127.0.0.1: it plays
//! the Oyenza server (the meeting, its keys, the finish, the notes) and
//! the speech service (a WebSocket that answers one word for every 300 ms
//! of sound, the last three not final yet; asked to translate, a piece of
//! translation after every word it makes final). The sound says where it is: every 300 ms
//! block of it holds its own number, and the stand-in names each word after
//! the block it heard, so a transcript that lost, doubled or reordered
//! anything over a dropped line reads wrong. Runs on Windows (WinHTTP) and
//! on the Mac (URLSession); std only.

use super::*;
use crate::events::AppEvent;
use poni_core::notes::Reply;
use std::collections::HashSet;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};

const BLOCK: usize = notes::RATE as usize * 3 / 10;
const CHUNK: usize = notes::RATE as usize / 25;
const KEY: &str = "pc-key";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Clean,
    /// The first line dies without a goodbye after 7 s of sound.
    Abort,
    /// The first line stops answering after 7 s of sound (and stays open).
    Stall,
    /// Every line is refused at once, as a used or wrong key is.
    Refuse,
}

#[derive(Clone, Copy)]
struct Plan {
    offer: bool,
    /// The key ask answers this, with this error.
    refuse_key: Option<(u16, &'static str)>,
    mode: Mode,
    /// The finish won't take a transcript (409 not_live).
    refuse_transcript: bool,
    /// The PC asks for Live translation, and the server doesn't take it
    /// (an older one, or its switch is off).
    translate: bool,
    no_translate: bool,
}

impl Default for Plan {
    fn default() -> Plan {
        Plan { offer: true, refuse_key: None, mode: Mode::Clean, refuse_transcript: false, translate: false, no_translate: false }
    }
}

#[derive(Default)]
struct Seen {
    meetings: u32,
    keys: u32,
    used: HashSet<String>,
    log: Vec<String>,
    finish: Vec<String>,
}

struct Stand {
    port: u16,
    plan: Plan,
    seen: Mutex<Seen>,
}

impl Stand {
    fn start(plan: Plan) -> Arc<Stand> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let s = Arc::new(Stand { port: listener.local_addr().unwrap().port(), plan, seen: Mutex::default() });
        let me = s.clone();
        std::thread::spawn(move || {
            for c in listener.incoming().flatten() {
                let me = me.clone();
                std::thread::spawn(move || me.serve(c));
            }
        });
        s
    }

    fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn setup(&self) -> Setup {
        Setup { api: Some((self.base(), KEY.into())), lang: Lang::Auto, translate: self.plan.translate.then_some(notes::ZH_EN), quiet: Duration::from_secs(2) }
    }

    fn log(&self, line: String) {
        self.seen.lock().unwrap().log.push(line);
    }

    fn logged(&self) -> Vec<String> {
        self.seen.lock().unwrap().log.clone()
    }

    fn serve(&self, mut c: TcpStream) {
        let _ = c.set_read_timeout(Some(Duration::from_secs(20)));
        let mut head = Vec::new();
        let mut b = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            if c.read(&mut b).unwrap_or(0) == 0 || head.len() > 16 * 1024 {
                return;
            }
            head.push(b[0]);
        }
        let head = String::from_utf8_lossy(&head).to_string();
        let mut lines = head.lines();
        let mut first = lines.next().unwrap_or("").split(' ');
        let (method, path) = (first.next().unwrap_or("").to_string(), first.next().unwrap_or("").to_string());
        let header = |name: &str| head.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string()));
        let auth = header("authorization").unwrap_or_default();
        if header("upgrade").is_some_and(|u| u.eq_ignore_ascii_case("websocket")) {
            return self.speech(c, &auth, &header("sec-websocket-key").unwrap_or_default());
        }
        let len: usize = header("content-length").and_then(|l| l.parse().ok()).unwrap_or(0);
        let mut body = vec![0u8; len];
        if c.read_exact(&mut body).is_err() {
            return;
        }
        let body = String::from_utf8_lossy(&body).to_string();
        let (status, answer) = if auth != format!("Bearer {KEY}") { (401, r#"{"error":"unauthorized"}"#.to_string()) } else { self.oyenza(&method, &path, &body) };
        let _ = write!(c, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}", answer.len());
    }

    /// The Oyenza server's side.
    fn oyenza(&self, method: &str, path: &str, body: &str) -> (u16, String) {
        let p = self.plan;
        let mut seen = self.seen.lock().unwrap();
        let parts: Vec<&str> = path.trim_start_matches("/island/notes").split('/').filter(|s| !s.is_empty()).collect();
        match (method, parts.as_slice()) {
            ("POST", []) => {
                seen.meetings += 1;
                let id = format!("m{}", seen.meetings);
                seen.log.push(format!("start {id}{}", if body.contains(r#""translate":{"from":"zh","to":"en"}"#) { " translate" } else { "" }));
                let live = match (p.offer, p.no_translate) {
                    (false, _) => "",
                    (true, true) => r#","live":{"left_min":600,"cap_min":600}"#,
                    (true, false) => r#","translate":true,"live":{"left_min":600,"cap_min":600,"translate":true}"#,
                };
                (200, format!(r#"{{"id":"{id}","part_max":12582912,"max_secs":10800,"today":{{"used_min":0,"cap_min":240}}{live}}}"#))
            }
            ("POST", [id, "live"]) => {
                if let Some((status, e)) = p.refuse_key {
                    seen.log.push(format!("key {id} refused"));
                    return (status, format!(r#"{{"error":"{e}"}}"#));
                }
                seen.keys += 1;
                let n = seen.keys;
                seen.log.push(format!("key {id} {n}"));
                (200, format!(r#"{{"key":"k{}","url":"ws://127.0.0.1:{}/transcribe-websocket","model":"live-v1","open_secs":60,"max_secs":3600}}"#, seen.keys, self.port))
            }
            ("POST", [id, "part", n]) => {
                seen.log.push(format!("part {id} {n}"));
                (200, format!(r#"{{"next":{},"secs":1}}"#, n.parse::<u32>().unwrap_or(0) + 1))
            }
            ("POST", [id, "finish"]) => {
                let live = body.contains("transcript");
                seen.log.push(format!("finish {id}{}", if live { " live" } else { "" }));
                if live && p.refuse_transcript {
                    return (409, r#"{"error":"not_live"}"#.into());
                }
                seen.finish.push(body.to_string());
                (202, r#"{"status":"working"}"#.into())
            }
            ("POST", [id, "ask"]) => {
                // What came with the question: how many turns, and the question itself.
                let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
                let turns = v["transcript"].as_array().map_or(0, |t| t.len());
                seen.log.push(format!("ask {id} {} turn(s) {}", turns.min(1), v["question"].as_str().unwrap_or("-")));
                match v["question"].as_str() {
                    Some("busy?") => (429, r#"{"error":"ask_busy"}"#.into()),
                    _ if turns == 0 => (400, r#"{"error":"empty"}"#.into()),
                    q => (200, format!(r#"{{"answer":["{} line one"," line two "]}}"#, q.unwrap_or("catch-up"))),
                }
            }
            ("GET", [id]) => {
                seen.log.push(format!("view {id}"));
                (200, r#"{"status":"done","secs":12,"notes":{"title":"Live test","lang":"en","summary":["Words came live"]},"transcript":[{"t":0,"who":"Speaker 1","text":"w0"}]}"#.into())
            }
            ("DELETE", [id]) => {
                seen.log.push(format!("delete {id}"));
                (200, r#"{"ok":true}"#.into())
            }
            _ => (404, r#"{"error":"no_notes"}"#.into()),
        }
    }

    /// The speech service's side: one stream.
    fn speech(&self, mut c: TcpStream, auth: &str, ws_key: &str) {
        let accept = base64(&sha1(format!("{ws_key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes()));
        if write!(c, "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n").is_err() {
            return;
        }
        let key = auth.strip_prefix("Bearer ").unwrap_or("").to_string();
        let (fresh, line) = {
            let mut seen = self.seen.lock().unwrap();
            let fresh = key.starts_with('k') && key[1..].parse::<u32>().is_ok_and(|n| n >= 1 && n <= seen.keys) && seen.used.insert(key.clone());
            (fresh, seen.used.len())
        };
        if !fresh || self.plan.mode == Mode::Refuse {
            self.log(format!("line refused {key}"));
            let _ = send_text(&mut c, r#"{"tokens":[],"error_code":401,"error_type":"unauthenticated"}"#);
            let _ = c.write_all(&[0x88, 0x02, 0x03, 0xe8]);
            return;
        }
        let bad = line == 1 && matches!(self.plan.mode, Mode::Abort | Mode::Stall);
        let (mut samples, mut names, mut done, mut said) = (0usize, Vec::<i16>::new(), 0usize, 0usize);
        let mut started = false;
        let mut translating = false;
        let mut partial = Vec::new();
        loop {
            let Ok((op, data)) = read_frame(&mut c) else { return };
            match op {
                1 if !started => {
                    started = true;
                    let v: serde_json::Value = serde_json::from_slice(&data).unwrap_or_default();
                    translating = v["translation"]["type"].as_str() == Some("one_way");
                    let asked = v["translation"]["target_language"].as_str().map(|t| format!(" translate={t}")).unwrap_or_default();
                    self.log(format!("line {line} model={} hints={}{asked}", v["model"].as_str().unwrap_or(""), v["language_hints"][0].as_str().unwrap_or("")));
                }
                2 => {
                    partial.extend_from_slice(&data);
                    let whole = partial.len() / 2 * 2;
                    for s in partial[..whole].chunks_exact(2) {
                        if samples % BLOCK == 0 {
                            names.push(i16::from_le_bytes([s[0], s[1]]));
                        }
                        samples += 1;
                    }
                    partial.drain(..whole);
                    if bad && samples >= notes::RATE as usize * 7 {
                        if self.plan.mode == Mode::Abort {
                            self.log(format!("line {line} aborted"));
                            let _ = c.shutdown(Shutdown::Both);
                            return;
                        }
                        continue;
                    }
                    let n = samples / BLOCK;
                    if n > said {
                        said = n;
                        let from = done;
                        done = done.max(n.saturating_sub(3));
                        if send_text(&mut c, &tokens(&names, from, n, done, false, translating)).is_err() {
                            return;
                        }
                    }
                }
                1 if data.is_empty() => {
                    if bad && samples >= notes::RATE as usize * 7 {
                        continue;
                    }
                    let n = samples / BLOCK;
                    self.log(format!("line {line} ended with {n} words"));
                    let _ = send_text(&mut c, &tokens(&names, done, n, n, true, translating));
                    let _ = c.write_all(&[0x88, 0x02, 0x03, 0xe8]);
                    return;
                }
                8 => return,
                _ => {}
            }
        }
    }
}

/// The speech service's answer, as it gives it: the words from `from` (the first not
/// yet final: a final word comes once) to `n`, those before `done` final.
/// Translating, every word says so, and after the final ones comes their
/// translation: final, with no times.
fn tokens(names: &[i16], from: usize, n: usize, done: usize, finished: bool, translating: bool) -> String {
    let mut t: Vec<serde_json::Value> = (from..n)
        .map(|k| {
            let mut w = serde_json::json!({"text": format!(" w{}", names[k]), "start_ms": k * 300, "end_ms": k * 300 + 280, "is_final": k < done, "speaker": "1"});
            if translating {
                w["translation_status"] = "original".into();
            }
            w
        })
        .collect();
    if translating {
        t.extend((from..done.min(n)).map(|k| serde_json::json!({"text": format!(" t{}", names[k]), "is_final": true, "speaker": "1", "language": "en", "source_language": "zh", "translation_status": "translation"})));
    }
    serde_json::json!({"tokens": t, "final_audio_proc_ms": done * 300, "total_audio_proc_ms": n * 300, "finished": finished}).to_string()
}

fn read_frame(c: &mut TcpStream) -> std::io::Result<(u8, Vec<u8>)> {
    let (mut op, mut all) = (0u8, Vec::new());
    loop {
        let mut h = [0u8; 2];
        c.read_exact(&mut h)?;
        let mut len = (h[1] & 0x7f) as u64;
        if len == 126 {
            let mut b = [0u8; 2];
            c.read_exact(&mut b)?;
            len = u16::from_be_bytes(b) as u64;
        } else if len == 127 {
            let mut b = [0u8; 8];
            c.read_exact(&mut b)?;
            len = u64::from_be_bytes(b);
        }
        let mut mask = [0u8; 4];
        if h[1] & 0x80 != 0 {
            c.read_exact(&mut mask)?;
        }
        let mut data = vec![0u8; len as usize];
        c.read_exact(&mut data)?;
        if h[1] & 0x80 != 0 {
            data.iter_mut().enumerate().for_each(|(i, b)| *b ^= mask[i % 4]);
        }
        if h[0] & 0x0f != 0 {
            op = h[0] & 0x0f;
        }
        if op == 9 {
            continue;
        }
        all.extend_from_slice(&data);
        if h[0] & 0x80 != 0 {
            return Ok((op, all));
        }
    }
}

fn send_text(c: &mut TcpStream, s: &str) -> std::io::Result<()> {
    let mut f = vec![0x81u8];
    match s.len() {
        n if n < 126 => f.push(n as u8),
        n if n < 65536 => {
            f.push(126);
            f.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            f.push(127);
            f.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    f.extend_from_slice(s.as_bytes());
    c.write_all(&f)
}

fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let mut m = data.to_vec();
    m.push(0x80);
    while m.len() % 64 != 56 {
        m.push(0);
    }
    m.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for block in m.chunks(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([block[i * 4], block[i * 4 + 1], block[i * 4 + 2], block[i * 4 + 3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A827999),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let t = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*wi);
            (e, d, c, b, a) = (d, c, b.rotate_left(30), a, t);
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e]) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out = [0u8; 20];
    for (i, x) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&x.to_be_bytes());
    }
    out
}

fn base64(b: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            s.push(if i <= c.len() { A[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    s
}

/// `blocks` × 300 ms of sound, each block holding its own number, fed in
/// 40 ms chunks at four times real speed.
fn feed(f: &Feed, blocks: usize) {
    let pcm: Vec<i16> = (0..blocks * BLOCK).map(|i| (i / BLOCK) as i16).collect();
    for c in pcm.chunks(CHUNK) {
        f.push(c);
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn words(h: &Heard) -> String {
    h.lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join(" ")
}

fn expected(blocks: usize) -> String {
    (0..blocks).map(|k| format!("w{k}")).collect::<Vec<_>>().join(" ")
}

#[test]
fn a_known_answer_for_the_handshake() {
    assert_eq!(base64(&sha1(b"dGhlIHNhbXBsZSBub25jZQ==258EAFA5-E914-47DA-95CA-C5AB0DC85B11")), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
}

#[test]
fn live_words_come_whole_on_a_clean_line() {
    let s = Stand::start(Plan::default());
    let mut lw = LiveWords::start(s.setup()).unwrap();
    feed(&lw.feed(), 40);
    let shown = lw.changed().expect("the page heard about it");
    assert_eq!(shown.0, State::On);
    assert!(!shown.1.turns.is_empty());
    let h = lw.finish().expect("heard");
    assert_eq!((h.id.as_str(), h.whole, h.lost_ms), ("m1", true, 0));
    assert_eq!(words(&h), expected(40));
    let log = s.logged();
    assert!(log.contains(&"line 1 model=live-v1 hints=id".to_string()), "{log:?}");
    assert!(log.contains(&"line 1 ended with 40 words".to_string()), "{log:?}");
    assert_eq!(s.seen.lock().unwrap().keys, 1);
}

#[test]
fn a_line_that_dies_comes_back_with_nothing_lost() {
    let s = Stand::start(Plan { mode: Mode::Abort, ..Plan::default() });
    let lw = LiveWords::start(s.setup()).unwrap();
    feed(&lw.feed(), 50);
    let h = lw.finish().expect("heard");
    assert_eq!(words(&h), expected(50), "{:?}", s.logged());
    assert!(h.whole && h.usable());
    assert!(s.logged().contains(&"line 1 aborted".to_string()));
    assert_eq!(s.seen.lock().unwrap().keys, 2);
}

#[test]
fn a_line_gone_quiet_is_noticed_and_replaced() {
    let s = Stand::start(Plan { mode: Mode::Stall, ..Plan::default() });
    let lw = LiveWords::start(s.setup()).unwrap();
    // 18 s of sound over 4.5 s: the quiet (2 s here) shows a third of the way in.
    feed(&lw.feed(), 60);
    let h = lw.finish().expect("heard");
    assert_eq!(words(&h), expected(60), "{:?}", s.logged());
    assert!(h.whole);
    assert_eq!(s.seen.lock().unwrap().keys, 2);
}

#[test]
fn not_offered_or_no_minutes_left_means_no_live_words_and_no_meeting_left_open() {
    for (plan, off) in [(Plan { offer: false, ..Plan::default() }, Off::NotOffered), (Plan { refuse_key: Some((429, "live_cap")), ..Plan::default() }, Off::Cap)] {
        let s = Stand::start(plan);
        let mut lw = LiveWords::start(s.setup()).unwrap();
        feed(&lw.feed(), 10);
        let (t0, mut state) = (Instant::now(), None);
        while t0.elapsed() < Duration::from_secs(10) && state != Some(State::Off(off)) {
            state = lw.changed().map(|c| c.0).or(state);
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(state, Some(State::Off(off)));
        assert_eq!(lw.finish(), None);
        assert!(s.logged().contains(&"delete m1".to_string()), "{:?}", s.logged());
    }
}

#[test]
fn lines_refused_again_and_again_stop_live_words() {
    let s = Stand::start(Plan { mode: Mode::Refuse, ..Plan::default() });
    let mut lw = LiveWords::start(s.setup()).unwrap();
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(20) && lw.changed().map(|c| c.0) != Some(State::Off(Off::GaveUp)) {
        lw.feed().push(&[0; CHUNK]);
        std::thread::sleep(Duration::from_millis(40));
    }
    assert_eq!(lw.finish(), None);
    assert_eq!(s.seen.lock().unwrap().keys, live::MAX_FAILED_STREAMS);
    assert!(s.logged().contains(&"delete m1".to_string()));
}

/// A meeting's recording as the hand-over gets it: one part of a second.
fn take(dir: &std::path::Path) -> crate::services::notes::Take {
    std::fs::create_dir_all(dir).unwrap();
    let mut w = poni_core::ielts::WavWriter::create(&dir.join("part-000.wav")).unwrap();
    w.write(&[0; notes::RATE as usize]).unwrap();
    let (path, _) = w.finish().unwrap();
    crate::services::notes::Take { dir: dir.to_path_buf(), parts: vec![path], secs: 12.0 }
}

fn hand_over(s: &Stand, live: Option<LiveWords>, dir: &std::path::Path) -> Reply {
    let (tx, rx) = std::sync::mpsc::channel();
    #[cfg(windows)]
    let sink = crate::events::EventSink::new(tx, crate::events::SendHwnd(0));
    #[cfg(target_os = "macos")]
    let sink = crate::events::EventSink::new(tx);
    let job = crate::services::notes::Job { take: take(&dir.join("audio")), started: Default::default(), lang: Lang::Auto, translate: s.plan.translate.then_some(notes::ZH_EN), api: Some((s.base(), KEY.into())), out: dir.join("notes"), live };
    crate::services::notes::send(job, &sink);
    loop {
        match rx.recv_timeout(Duration::from_secs(60)).expect("an answer") {
            AppEvent::Notes(r) if matches!(*r, Reply::Saved(_) | Reply::Failed(_)) => return *r,
            _ => {}
        }
    }
}

fn scratch(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("studio-notes-live-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

#[test]
fn a_meeting_heard_live_goes_up_as_words_not_audio() {
    let s = Stand::start(Plan::default());
    let lw = LiveWords::start(s.setup()).unwrap();
    feed(&lw.feed(), 20);
    let dir = scratch("words");
    let r = hand_over(&s, Some(lw), &dir);
    assert!(matches!(&r, Reply::Saved(saved) if saved.notes.title == "Live test"), "{r:?}");
    let log = s.logged();
    assert!(log.contains(&"finish m1 live".to_string()), "{log:?}");
    assert!(!log.iter().any(|l| l.starts_with("part ")), "no audio went up: {log:?}");
    let body: serde_json::Value = serde_json::from_str(&s.seen.lock().unwrap().finish[0]).unwrap();
    assert_eq!(body["secs"].as_f64(), Some(12.0));
    assert_eq!(body["transcript"][0]["text"].as_str(), Some(expected(20).as_str()));
    assert!(!dir.join("audio").exists(), "the recording goes once the notes are saved");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_translated_meeting_asks_for_it_and_hands_over_both_lines() {
    let s = Stand::start(Plan { translate: true, ..Plan::default() });
    let mut lw = LiveWords::start(s.setup()).unwrap();
    feed(&lw.feed(), 20);
    let shown = lw.changed().expect("the page heard about it").1;
    assert!(!shown.untranslated && shown.tr.len() == shown.turns.len() && !shown.tr[0].is_empty(), "{shown:?}");
    let dir = scratch("translated");
    let r = hand_over(&s, Some(lw), &dir);
    assert!(matches!(r, Reply::Saved(_)), "{r:?}");
    let log = s.logged();
    assert!(log.contains(&"start m1 translate".to_string()), "{log:?}");
    assert!(log.contains(&"line 1 model=live-v1 hints=zh translate=en".to_string()), "{log:?}");
    let body: serde_json::Value = serde_json::from_str(&s.seen.lock().unwrap().finish[0]).unwrap();
    assert_eq!(body["transcript"][0]["text"].as_str(), Some(expected(20).as_str()));
    assert_eq!(body["transcript"][0]["tr"].as_str(), Some((0..20).map(|k| format!("t{k}")).collect::<Vec<_>>().join(" ").as_str()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_server_that_does_not_translate_gets_plain_live_words() {
    let s = Stand::start(Plan { translate: true, no_translate: true, ..Plan::default() });
    let mut lw = LiveWords::start(s.setup()).unwrap();
    feed(&lw.feed(), 20);
    let shown = lw.changed().expect("the page heard about it").1;
    assert!(shown.untranslated && shown.tr.is_empty(), "{shown:?}");
    let h = lw.finish().expect("heard");
    assert_eq!(words(&h), expected(20));
    assert!(h.lines.iter().all(|l| l.tr.is_empty()));
    // Nothing was asked of the speech service that the server didn't agree to.
    assert!(s.logged().contains(&"line 1 model=live-v1 hints=id".to_string()), "{:?}", s.logged());
}

#[test]
fn words_the_server_wont_take_give_way_to_the_audio() {
    let s = Stand::start(Plan { refuse_transcript: true, ..Plan::default() });
    let lw = LiveWords::start(s.setup()).unwrap();
    feed(&lw.feed(), 12);
    let dir = scratch("audio");
    let r = hand_over(&s, Some(lw), &dir);
    assert!(matches!(r, Reply::Saved(_)), "{r:?}");
    let log = s.logged();
    let at = |l: &str| log.iter().position(|x| x == l).unwrap_or_else(|| panic!("{l} in {log:?}"));
    assert!(at("finish m1 live") < at("delete m1") && at("delete m1") < at("start m2") && at("start m2") < at("part m2 0") && at("part m2 0") < at("finish m2"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Waits for the question's answer (or its refusal) to land.
fn answered(live: &mut LiveWords) -> Ask {
    let until = Instant::now() + Duration::from_secs(20);
    let mut last = Ask::None;
    while Instant::now() < until {
        if let Some(a) = live.asked() {
            last = a;
        }
        if !matches!(last, Ask::None | Ask::Waiting { .. }) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    last
}

#[test]
fn oyen_is_asked_about_the_meeting_so_far_while_the_words_keep_coming() {
    let s = Stand::start(Plan::default());
    let mut live = LiveWords::start(s.setup()).unwrap();
    // Before anything was heard there is nothing to answer from, and nothing is sent.
    assert!(live.ask(""));
    assert_eq!(answered(&mut live), Ask::Failed { question: String::new(), why: asking::Problem::NoWords });
    let f = live.feed();
    feed(&f, 20);
    std::thread::sleep(Duration::from_millis(600));
    // Catch me up: the words so far go with it, and the lines come back tidy.
    assert!(live.ask("  "));
    match answered(&mut live) {
        Ask::Answer { question, lines, at } => {
            assert_eq!((question.as_str(), lines), ("", vec!["catch-up line one".to_string(), "line two".to_string()]));
            assert!(at > 1.0, "{at}");
        }
        other => panic!("{other:?}"),
    }
    // A question, then a refusal in plain words.
    assert!(live.ask("siapa  yang kirim?"));
    assert!(matches!(answered(&mut live), Ask::Answer { question, .. } if question == "siapa yang kirim?"));
    assert!(live.ask("busy?"));
    assert_eq!(answered(&mut live), Ask::Failed { question: "busy?".into(), why: asking::Problem::Busy });
    // Back to the words: nothing shows, and an answer on its way is dropped.
    assert!(live.ask("late"));
    live.ask_close();
    std::thread::sleep(Duration::from_millis(700));
    let mut last = Ask::Waiting { question: "?".into() };
    while let Some(a) = live.asked() {
        last = a;
    }
    assert_eq!(last, Ask::None);
    // The line never noticed: the meeting still comes whole.
    feed(&f, 10);
    let h = live.finish().unwrap();
    assert!(h.whole, "{} ms lost", h.lost_ms);
    assert_eq!(words(&h), expected(30));
    let asks: Vec<String> = s.logged().into_iter().filter(|l| l.starts_with("ask ")).collect();
    assert_eq!(asks, ["ask m1 1 turn(s) -", "ask m1 1 turn(s) siapa yang kirim?", "ask m1 1 turn(s) busy?", "ask m1 1 turn(s) late"]);
}
