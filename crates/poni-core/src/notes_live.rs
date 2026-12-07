//! Live words for Meeting notes (Studio Pro): while a meeting is recorded,
//! its sound also goes straight from this PC to the live speech service
//! of Jatevo AI's audio API, and the words come back as people talk. After
//! Stop the server only writes the notes from those words: nothing waits
//! for the audio to go up and be heard. The recording is still made and
//! kept, so a meeting whose live words broke off is handed over the way it
//! always was.
//!
//! This is the part without a network: the Oyenza server's answers (it
//! hands out a single-use key for each stream: the contract,
//! `~/projects/studio-notes/CONTRACT.md`, "Live words"), the speech
//! service's messages, the words so far ([`Live`]), what is sent again when
//! a line drops, and the transcript handed over. The sockets and the worker
//! are `services/notes_live.rs`.

use crate::notes::{Lang, Line, Translate, PATH, RATE};
use serde_json::{json, Value};
use std::collections::VecDeque;

/// Sound kept for sending again: what the speech service hasn't made final yet. A line
/// down for longer than this leaves a gap, and the meeting is handed over
/// as audio instead.
pub const MAX_BACKLOG: usize = RATE as usize * 120;
/// A live service answers all the time, in silence too (its longest quiet
/// over 40 s of silence was 1.1 s): nothing for this long is a dead line.
pub const QUIET_S: f64 = 10.0;
/// Streams in a row that ended without a word before the worker stops
/// trying (a meeting takes up to 12 keys: the server's own limit).
pub const MAX_FAILED_STREAMS: u32 = 4;
/// Sound lost on the way (a gap) up to this is still a whole meeting.
pub const GAP_OK_MS: u64 = 1_000;
/// A new line of the transcript after a pause this long, even from the same voice.
const PAUSE_MS: u64 = 3_000;
/// The server's limits on a transcript (catat-server `notes.ts`): past
/// them the meeting goes as audio.
const MAX_LINES: usize = 20_000;
const MAX_CHARS: usize = 600_000;
/// Turns the page keeps for showing, and the most of each. A translated
/// meeting's turns are a sentence each, in two lines: more of them.
const SHOWN_TURNS: usize = 4;
const SHOWN_TURNS_TRANSLATED: usize = 6;
const SHOWN_CHARS: usize = 280;

// ---------------------------------------------------------------- the Oyenza server

pub fn key_url(base: &str, id: &str) -> String {
    format!("{base}{PATH}/{}/live", crate::urlenc::encode(id))
}

/// `POST /island/notes` while live words are on: the month's minutes. No
/// `live` in the answer: the server doesn't offer them (switched off, or an
/// older server).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Offer {
    pub left_min: u32,
    pub cap_min: u32,
    /// The server takes a translated meeting (`live.translate`): without
    /// it the words show as they are said, and nothing is translated.
    pub translate: bool,
}

pub fn parse_offer(body: &str) -> Option<Offer> {
    let v: Value = serde_json::from_str(body).ok()?;
    let l = &v["live"];
    Some(Offer { left_min: l["left_min"].as_u64()?.min(u32::MAX as u64) as u32, cap_min: l["cap_min"].as_u64()?.min(u32::MAX as u64) as u32, translate: l["translate"].as_bool() == Some(true) })
}

/// `POST /island/notes/:id/live`: one stream's single-use key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    pub key: String,
    pub url: String,
    pub model: String,
    /// Seconds to open the stream in, and the longest it runs.
    pub open_secs: u32,
    pub max_secs: u32,
}

pub fn parse_key(body: &str) -> Option<Key> {
    let v: Value = serde_json::from_str(body).ok()?;
    let s = |k: &str| v[k].as_str().map(str::to_string).filter(|s| !s.is_empty());
    let n = |k: &str| v[k].as_u64().map(|n| n.min(u32::MAX as u64) as u32);
    Some(Key { key: s("key")?, url: s("url")?, model: s("model")?, open_secs: n("open_secs").unwrap_or(60), max_secs: n("max_secs")? })
}

/// Why live words stopped for this meeting, or never started. The meeting
/// is recorded either way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Off {
    /// The server doesn't offer them (no `live` in its answer, 404 `live_off`).
    NotOffered,
    /// The month's live minutes are used (429 `live_cap`).
    Cap,
    /// 403 `pro_required`, 401: not this account's.
    NotAllowed,
    /// Streams kept failing, the meeting's keys ran out, or the line was
    /// down too long.
    GaveUp,
}

/// Where the live words stand, for the page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    /// Asking for a key and opening the line.
    #[default]
    Connecting,
    On,
    /// The line dropped: a new one is on its way, the words catch up.
    Again,
    Off(Off),
}

/// What a refused key ask means: stop for this meeting, or ask again later.
pub fn key_refused(status: u16, body: &str) -> Option<Off> {
    let e = serde_json::from_str::<Value>(body).ok().and_then(|v| v["error"].as_str().map(str::to_string)).unwrap_or_default();
    match (status, e.as_str()) {
        (_, "live_off") => Some(Off::NotOffered),
        (_, "live_cap") => Some(Off::Cap),
        (401, _) | (403, _) => Some(Off::NotAllowed),
        // 12 keys used, too long, or the meeting is gone or handed over.
        (_, "live_busy" | "too_long" | "not_open" | "no_notes") | (404 | 409 | 413, _) => Some(Off::GaveUp),
        // 502 live_failed, a busy server, anything else: try again.
        _ => None,
    }
}

// ---------------------------------------------------------------- the speech service's side

/// A stream's address: `wss://host[:port]/path`. Plain `ws://` only to this
/// PC itself (the tests' stand-in).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub tls: bool,
    pub host: String,
    pub port: u16,
    pub path: String,
}

pub fn parse_endpoint(url: &str) -> Option<Endpoint> {
    let (tls, rest) = if let Some(r) = url.strip_prefix("wss://") { (true, r) } else { (false, url.strip_prefix("ws://")?) };
    let (hostport, path) = rest.find('/').map_or((rest, "/"), |i| (&rest[..i], &rest[i..]));
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().ok()?),
        None => (hostport, if tls { 443 } else { 80 }),
    };
    let ok = !host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') && !path.contains(char::is_whitespace);
    (ok && (tls || host == "127.0.0.1" || host == "localhost")).then(|| Endpoint { tls, host: host.into(), port, path: path.into() })
}

/// The first message of a stream: 16 kHz mono PCM, Indonesian and English,
/// voices told apart. No endpoint detection: the speech service says it spoils the
/// speaker labels. A translated meeting expects its own two languages
/// instead, and asks for everything said in its second one too: one way,
/// so what is already said in that language comes back as it is.
pub fn start_message(model: &str, lang: Lang, translate: Option<Translate>) -> String {
    let hints = match translate {
        Some(t) => [t.from, t.to],
        None if lang == Lang::En => ["en", "id"],
        None => ["id", "en"],
    };
    let mut m = json!({
        "model": model, "audio_format": "pcm_s16le", "sample_rate": RATE, "num_channels": 1,
        "language_hints": hints, "enable_speaker_diarization": true,
    });
    if let Some(t) = translate {
        m["translation"] = json!({ "type": "one_way", "target_language": t.to });
    }
    m.to_string()
}

/// One word (or a piece of one) as the speech service gives it.
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    /// Milliseconds from the start of the meeting.
    pub start: u64,
    pub end: u64,
    /// The voice, counted on across streams: a new stream's labels are new
    /// people (the speech service starts its own again at 1).
    pub who: u32,
    /// A piece of the translation of the words before it, not something
    /// said. It has no time of its own: it stands at the end of the last
    /// word said.
    pub tr: bool,
}

/// What a message from the speech service brought.
#[derive(Debug, PartialEq)]
pub enum Got {
    /// Words came (or nothing new): `finished` once the stream ended after
    /// the empty message that ends it.
    Words { fresh: usize, finished: bool },
    /// The service refused or ended the stream, with its own word for why.
    Error { code: u64, kind: String },
    Unreadable,
}

/// The meeting's words so far, and the sound not yet made final.
#[derive(Default)]
pub struct Live {
    pub done: Vec<Word>,
    /// Words the speech service may still change (shown grey).
    pub grey: Vec<Word>,
    /// Where this stream's time 0 is in the meeting.
    base_ms: u64,
    labels: Vec<String>,
    first_label: u32,
    backlog: VecDeque<i16>,
    /// The meeting position (in samples) of the backlog's first sample.
    backlog_at: u64,
    /// Up to here in the meeting nothing waits any more.
    settled_ms: u64,
    /// Sound that never reached the speech service: the backlog overflowed while a
    /// line was down, or the worker couldn't keep up.
    pub lost_ms: u64,
    /// Bumped on every change the page would show.
    pub changes: u64,
    /// The meeting is translated: a turn ends with its sentence, so each
    /// stands over its own translation.
    pub translating: bool,
}

fn ms(samples: u64) -> u64 {
    samples * 1000 / RATE as u64
}

impl Live {
    /// Sound on its way out, kept until its words are final.
    pub fn heard(&mut self, pcm: &[i16]) {
        self.backlog.extend(pcm);
        if self.backlog.len() > MAX_BACKLOG {
            let n = self.backlog.len() - MAX_BACKLOG;
            self.backlog.drain(..n);
            self.backlog_at += n as u64;
        }
    }

    /// Sound that never got here (the feed was full): a gap of `samples`.
    pub fn skipped(&mut self, samples: u64) {
        self.backlog_at += samples + self.backlog.len() as u64;
        self.backlog.clear();
        self.lost_ms += ms(samples);
    }

    /// Sound sent that has no final words yet.
    pub fn waiting_ms(&self) -> u64 {
        ms(self.backlog.len() as u64)
    }

    /// The meeting's length so far, by the sound that came in.
    pub fn heard_ms(&self) -> u64 {
        ms(self.backlog_at + self.backlog.len() as u64)
    }

    /// A line dropped: the sound the next stream starts with (everything
    /// after the last settled moment).
    pub fn again(&mut self) -> Vec<i16> {
        if !self.grey.is_empty() {
            self.grey.clear();
            self.changes += 1;
        }
        let want = self.settled_ms;
        self.trim(want);
        let at = ms(self.backlog_at);
        self.lost_ms += at.saturating_sub(want);
        self.settled_ms = self.settled_ms.max(at);
        self.base_ms = at;
        self.first_label += self.labels.len() as u32;
        self.labels.clear();
        self.backlog.iter().copied().collect()
    }

    fn trim(&mut self, to_ms: u64) {
        let to = to_ms * RATE as u64 / 1000;
        let n = (to.saturating_sub(self.backlog_at) as usize).min(self.backlog.len());
        self.backlog.drain(..n);
        self.backlog_at += n as u64;
    }

    fn who(&mut self, label: &str) -> u32 {
        let i = self.labels.iter().position(|l| l == label).unwrap_or_else(|| {
            self.labels.push(label.into());
            self.labels.len() - 1
        });
        self.first_label + i as u32 + 1
    }

    /// One message from the speech service.
    pub fn take(&mut self, body: &str) -> Got {
        let Ok(v) = serde_json::from_str::<Value>(body) else { return Got::Unreadable };
        if let Some(code) = v["error_code"].as_u64() {
            return Got::Error { code, kind: v["error_type"].as_str().unwrap_or("").chars().take(60).collect() };
        }
        let had_grey = !self.grey.is_empty();
        self.grey.clear();
        let mut fresh = 0;
        for t in v["tokens"].as_array().into_iter().flatten() {
            let text = t["text"].as_str().unwrap_or("");
            // `<end>`, `<fin>`: markers, not words.
            if text.is_empty() || (text.starts_with('<') && text.ends_with('>')) {
                continue;
            }
            let fin = t["is_final"].as_bool() == Some(true);
            if t["translation_status"].as_str() == Some("translation") {
                // The translation of the words just made final. It comes
                // final, a clause at a time, with no times: one that isn't
                // final yet comes again, so it waits.
                if fin {
                    let at = self.done.last().map_or(self.base_ms, |w| w.end);
                    let who = match t["speaker"].as_str() {
                        Some(label) => self.who(label),
                        None => self.done.last().map_or(0, |w| w.who),
                    };
                    self.done.push(Word { text: text.into(), start: at, end: at, who, tr: true });
                    fresh += 1;
                }
                continue;
            }
            let who = self.who(t["speaker"].as_str().unwrap_or(""));
            let w = Word { text: text.into(), start: self.base_ms + t["start_ms"].as_u64().unwrap_or(0), end: self.base_ms + t["end_ms"].as_u64().unwrap_or(0), who, tr: false };
            fresh += 1;
            if fin {
                self.done.push(w)
            } else {
                self.grey.push(w)
            }
        }
        if fresh > 0 || had_grey {
            self.changes += 1;
        }
        // Silence is final too: no words wait in it.
        let heard = self.base_ms + v["final_audio_proc_ms"].as_u64().unwrap_or(0);
        let settled = heard.max(self.done.last().map_or(0, |w| w.end)).min(self.grey.first().map_or(u64::MAX, |w| w.start));
        self.settled_ms = self.settled_ms.max(settled);
        self.trim(self.settled_ms);
        Got::Words { fresh, finished: v["finished"].as_bool() == Some(true) }
    }

    /// The final words as turns: a new line when the voice changes or
    /// after a pause. `who` is "Speaker N": v1 shows no names (the speech service's
    /// labels swapped in a long real meeting), and the notes writer reads
    /// the turns. In a translated meeting a turn also ends with its
    /// sentence, and carries the translation that came after its words.
    pub fn lines(&self) -> Vec<Line> {
        let mut out: Vec<Line> = Vec::new();
        let (mut who, mut end) = (0, 0);
        for w in &self.done {
            if w.tr {
                // Under the turn it follows: the service translates what it has just made final.
                if let Some(l) = out.last_mut() {
                    l.tr.push_str(&w.text);
                }
                continue;
            }
            let sentence = self.translating && out.last().is_some_and(|l| ends_sentence(&l.text));
            if out.is_empty() || w.who != who || w.start >= end + PAUSE_MS || sentence {
                out.push(Line { t: w.start as f64 / 1000.0, who: format!("Speaker {}", w.who), ..Default::default() });
                who = w.who;
            }
            out.last_mut().unwrap().text.push_str(&w.text);
            end = w.end;
        }
        for l in &mut out {
            l.text = l.text.split_whitespace().collect::<Vec<_>>().join(" ");
            l.tr = l.tr.split_whitespace().collect::<Vec<_>>().join(" ");
        }
        out.retain(|l| !l.text.is_empty());
        out
    }

    /// The last few turns as the page shows them, the grey words at the
    /// end of the last. A turn starts with its "Speaker N:" when the voice
    /// is not the one of the turn above it (the first shown always has it),
    /// the same label the saved note's transcript carries.
    pub fn shown(&self) -> Shown {
        let mut lines = self.lines();
        let mut grey: String = self.grey.iter().map(|w| w.text.as_str()).collect();
        grey = grey.split_whitespace().collect::<Vec<_>>().join(" ");
        let keep = if self.translating { SHOWN_TURNS_TRANSLATED } else { SHOWN_TURNS };
        let last = lines.split_off(lines.len().saturating_sub(keep));
        let mut turns = Vec::with_capacity(last.len());
        let mut tr = Vec::new();
        for (i, l) in last.iter().enumerate() {
            let text = tail(&l.text, SHOWN_CHARS);
            turns.push(if i == 0 || last[i - 1].who != l.who { format!("{}: {text}", l.who) } else { text });
            if self.translating {
                tr.push(tail(&l.tr, SHOWN_CHARS));
            }
        }
        Shown { turns, tr, grey: tail(&grey, SHOWN_CHARS), untranslated: false }
    }
}

/// Whether a turn so far ends a sentence, by the full stops Chinese and
/// Japanese are written with. Not by `.`, `!` or `?`: those also stand
/// inside a sentence ("3.5", "Mr."), and a turn already in the language
/// read needs no line of its own for each.
pub fn ends_sentence(said: &str) -> bool {
    matches!(said.trim_end().chars().last(), Some('\u{3002}' | '\u{ff01}' | '\u{ff1f}'))
}

/// The end of `s`, at most `n` characters, cut at a space.
fn tail(s: &str, n: usize) -> String {
    let count = s.chars().count();
    if count <= n {
        return s.to_string();
    }
    let cut: String = s.chars().skip(count - n).collect();
    match cut.find(' ') {
        Some(i) => format!("\u{2026}{}", &cut[i + 1..]),
        None => format!("\u{2026}{cut}"),
    }
}

/// What the page shows of the live words.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub turns: Vec<String>,
    /// A translated meeting: each turn's translation, by its place in
    /// `turns` (empty while it hasn't come, or when the turn needs none).
    /// Empty when the meeting isn't translated.
    pub tr: Vec<String>,
    pub grey: String,
    /// Translation was asked for and the server doesn't offer it: the
    /// words show as they are said.
    pub untranslated: bool,
}

// ---------------------------------------------------------------- handing it over

/// A meeting heard live, as the worker ends it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Heard {
    /// The meeting on the Oyenza server (started with the recording).
    pub id: String,
    pub lines: Vec<Line>,
    /// The last stream ended properly and nothing was lost on the way:
    /// the transcript can stand for the audio.
    pub whole: bool,
    pub lost_ms: u64,
}

impl Heard {
    /// Good to hand over instead of the audio.
    pub fn usable(&self) -> bool {
        self.whole && !self.lines.is_empty() && self.lines.len() <= MAX_LINES && self.lines.iter().map(|l| l.text.len() + l.tr.len()).sum::<usize>() <= MAX_CHARS
    }
}

/// Whether a meeting's live words can stand for its audio.
pub fn whole(finished: bool, lost_ms: u64) -> bool {
    finished && lost_ms <= GAP_OK_MS
}

/// `POST …/finish` with the words heard live, and the recording's length.
pub fn finish_body(secs: f64, lines: &[Line]) -> String {
    let t: Vec<Value> = lines.iter().map(Line::json).collect();
    json!({ "secs": secs.max(0.0).round(), "transcript": t }).to_string()
}

/// The finish refused a transcript (409 `not_live`, 400 `empty`, 413
/// `too_big`): the audio goes instead.
pub fn transcript_refused(status: u16, body: &str) -> bool {
    let e = serde_json::from_str::<Value>(body).ok().and_then(|v| v["error"].as_str().map(str::to_string)).unwrap_or_default();
    matches!((status, e.as_str()), (409, _) | (413, _) | (400, "empty") | (_, "not_live" | "too_big"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tok(text: &str, s: u64, e: u64, fin: bool, who: &str) -> Value {
        json!({"text": text, "start_ms": s, "end_ms": e, "is_final": fin, "speaker": who})
    }

    fn msg(tokens: Vec<Value>, fin_ms: u64) -> String {
        json!({"tokens": tokens, "final_audio_proc_ms": fin_ms, "total_audio_proc_ms": fin_ms}).to_string()
    }

    #[test]
    fn the_servers_answers() {
        assert_eq!(key_url("http://127.0.0.1:9", "a b"), "http://127.0.0.1:9/island/notes/a%20b/live");
        assert_eq!(parse_offer(r#"{"id":"x","live":{"left_min":540,"cap_min":600}}"#), Some(Offer { left_min: 540, cap_min: 600, translate: false }));
        assert_eq!(parse_offer(r#"{"id":"x","translate":true,"live":{"left_min":9,"cap_min":360,"translate":true}}"#).map(|o| o.translate), Some(true));
        assert_eq!(parse_offer(r#"{"id":"x","max_secs":10800}"#), None, "an older server, or live words off");
        let k = parse_key(r#"{"key":"tmp","url":"wss://listen.example.com/transcribe-websocket","model":"live-v1","open_secs":60,"max_secs":3600}"#).unwrap();
        assert_eq!((k.key.as_str(), k.max_secs, k.open_secs), ("tmp", 3600, 60));
        assert_eq!(parse_key(r#"{"key":"","url":"wss://x/y","model":"m","max_secs":1}"#), None);
        assert_eq!(key_refused(429, r#"{"error":"live_cap","left_min":0,"cap_min":600}"#), Some(Off::Cap));
        assert_eq!(key_refused(404, r#"{"error":"live_off"}"#), Some(Off::NotOffered));
        assert_eq!(key_refused(403, r#"{"error":"pro_required"}"#), Some(Off::NotAllowed));
        assert_eq!(key_refused(429, r#"{"error":"live_busy"}"#), Some(Off::GaveUp));
        assert_eq!(key_refused(502, r#"{"error":"live_failed"}"#), None, "asked again later");
        assert_eq!(key_refused(503, ""), None);
        assert!(transcript_refused(409, r#"{"error":"not_live"}"#) && transcript_refused(413, r#"{"error":"too_big"}"#) && transcript_refused(400, r#"{"error":"empty"}"#));
        assert!(!transcript_refused(404, r#"{"error":"no_notes"}"#) && !transcript_refused(500, ""));
    }

    #[test]
    fn stream_addresses() {
        assert_eq!(
            parse_endpoint("wss://listen.example.com/transcribe-websocket"),
            Some(Endpoint { tls: true, host: "listen.example.com".into(), port: 443, path: "/transcribe-websocket".into() })
        );
        assert_eq!(parse_endpoint("ws://127.0.0.1:5123/t").map(|e| (e.tls, e.port)), Some((false, 5123)));
        assert_eq!(parse_endpoint("ws://example.com/t"), None, "plain only to this PC");
        assert_eq!(parse_endpoint("https://x/y"), None);
        assert_eq!(parse_endpoint("wss://a b/y"), None);
        let m: Value = serde_json::from_str(&start_message("live-v1", Lang::Auto, None)).unwrap();
        assert_eq!((m["sample_rate"].as_u64(), m["language_hints"][0].as_str(), m["enable_speaker_diarization"].as_bool()), (Some(16000), Some("id"), Some(true)));
        assert!(m.get("api_key").is_none(), "the key goes in the header, never in a message");
        assert!(m.get("translation").is_none(), "nothing is translated unless the meeting asks");
        assert_eq!(serde_json::from_str::<Value>(&start_message("m", Lang::En, None)).unwrap()["language_hints"][0], "en");
        let t: Value = serde_json::from_str(&start_message("m", Lang::Auto, Some(crate::notes::ZH_EN))).unwrap();
        assert_eq!(t["language_hints"], json!(["zh", "en"]));
        assert_eq!(t["translation"], json!({ "type": "one_way", "target_language": "en" }));
    }

    #[test]
    fn grey_words_are_replaced_and_final_ones_stay() {
        let mut l = Live::default();
        l.take(&msg(vec![tok("ha", 0, 200, false, "1")], 0));
        assert_eq!((l.done.len(), l.grey.len()), (0, 1));
        let c = l.changes;
        l.take(&msg(vec![tok("halo", 0, 300, true, "1"), tok(" se", 300, 400, false, "1")], 300));
        assert_eq!(l.lines(), vec![Line { t: 0.0, who: "Speaker 1".into(), text: "halo".into(), ..Default::default() }]);
        assert_eq!(l.shown(), Shown { turns: vec!["Speaker 1: halo".into()], grey: "se".into(), ..Default::default() });
        assert!(l.changes > c);
        l.take(&msg(vec![tok("<end>", 400, 400, true, "1")], 400));
        assert_eq!(l.done.len(), 1, "markers are not words");
    }

    /// A token as a translated stream gives it: what was said (`original`,
    /// or `none` when it needs no translation) with its times, or a piece
    /// of the translation, which has none.
    fn said(text: &str, s: u64, e: u64, fin: bool, who: &str, status: &str) -> Value {
        json!({"text": text, "start_ms": s, "end_ms": e, "is_final": fin, "speaker": who, "language": "zh", "translation_status": status})
    }

    fn translated(text: &str, who: &str) -> Value {
        json!({"text": text, "is_final": true, "speaker": who, "language": "en", "source_language": "zh", "translation_status": "translation"})
    }

    #[test]
    fn a_translated_meeting_keeps_each_sentence_over_its_translation() {
        let mut l = Live { translating: true, ..Default::default() };
        // Said, still grey: nothing of it is translated yet.
        l.take(&msg(vec![said("\u{6240}\u{4ee5}", 300, 700, false, "1", "original")], 0));
        assert_eq!((l.done.len(), l.shown().grey.as_str()), (0, "\u{6240}\u{4ee5}"));
        // A clause made final, then its translation in a message of its own.
        l.take(&msg(vec![said("\u{6240}\u{4ee5}", 300, 700, true, "1", "original"), said("\u{6728}\u{6750}\u{5f88}\u{8d35}\u{3002}", 700, 1900, true, "1", "original")], 1900));
        l.take(&msg(vec![translated("So", "1"), translated(" wood", "1"), translated(" is expensive.", "1")], 1900));
        // The next sentence of the same voice, with no pause: a turn of its own.
        l.take(&msg(vec![said("\u{597d}\u{3002}", 2000, 2400, true, "1", "original")], 2400));
        l.take(&msg(vec![translated("Okay.", "1")], 2400));
        // English needs no translation, and a full stop inside it starts no new turn.
        l.take(&msg(vec![said("Version", 2500, 2900, true, "2", "none"), said(" 3.", 2900, 3100, true, "2", "none"), said("5 is out.", 3100, 3600, true, "2", "none"), said(" Good.", 3600, 3900, true, "2", "none")], 3900));
        let lines = l.lines();
        assert_eq!(
            lines.iter().map(|x| (x.who.as_str(), x.text.as_str(), x.tr.as_str())).collect::<Vec<_>>(),
            [("Speaker 1", "\u{6240}\u{4ee5}\u{6728}\u{6750}\u{5f88}\u{8d35}\u{3002}", "So wood is expensive."), ("Speaker 1", "\u{597d}\u{3002}", "Okay."), ("Speaker 2", "Version 3.5 is out. Good.", "")]
        );
        assert_eq!((lines[0].t, lines[1].t), (0.3, 2.0), "a turn's time is its first word's: the translation has none");
        // Translated pieces are not sound: nothing waits on them, and a new line's people still count on.
        assert_eq!((l.done.iter().filter(|w| w.tr).count(), l.done.iter().filter(|w| w.tr).map(|w| w.who).max()), (4, Some(1)));
        let shown = l.shown();
        assert_eq!(shown.turns, ["Speaker 1: \u{6240}\u{4ee5}\u{6728}\u{6750}\u{5f88}\u{8d35}\u{3002}", "\u{597d}\u{3002}", "Speaker 2: Version 3.5 is out. Good."]);
        assert_eq!(shown.tr, ["So wood is expensive.", "Okay.", ""]);
        // Handed over with its second line, and counted with it.
        let body: Value = serde_json::from_str(&finish_body(4.0, &lines)).unwrap();
        assert_eq!((body["transcript"][0]["tr"].as_str(), body["transcript"][2].get("tr")), (Some("So wood is expensive."), None));
        assert!(Heard { id: "x".into(), lines: lines.clone(), whole: true, lost_ms: 0 }.usable());
        let long = Line { text: "x".into(), tr: "y".repeat(MAX_CHARS), ..Default::default() };
        assert!(!Heard { id: "x".into(), lines: vec![long], whole: true, lost_ms: 0 }.usable(), "the translation counts toward the server's limit");
    }

    #[test]
    fn a_meeting_that_is_not_translated_reads_a_translated_stream_as_plain_words() {
        // The same tokens without the meeting asking: no sentence turns, and
        // a translation that comes anyway is kept under its turn, not as words said.
        let mut l = Live::default();
        l.take(&msg(vec![said("\u{597d}\u{3002}", 0, 400, true, "1", "original"), said("\u{884c}\u{3002}", 400, 800, true, "1", "original")], 800));
        assert_eq!(l.lines().iter().map(|x| x.text.as_str()).collect::<Vec<_>>(), ["\u{597d}\u{3002}\u{884c}\u{3002}"]);
        assert!(l.shown().tr.is_empty());
        // A translation that isn't final yet is not shown: it comes again.
        let mut l = Live { translating: true, ..Default::default() };
        l.take(&msg(vec![said("\u{597d}\u{3002}", 0, 400, true, "1", "original"), json!({"text": "Ok", "is_final": false, "translation_status": "translation"})], 400));
        assert_eq!((l.done.len(), l.grey.len()), (1, 0));
        // A translation with nothing said before it (a line that began mid-sentence) is dropped, not shown alone.
        let mut l = Live { translating: true, ..Default::default() };
        l.take(&msg(vec![translated("Hello", "1")], 0));
        assert!(l.lines().is_empty());
    }

    #[test]
    fn a_dropped_line_starts_again_after_the_last_final_word_with_new_people() {
        let mut l = Live::default();
        l.heard(&vec![7; RATE as usize * 2]);
        l.take(&msg(vec![tok("satu", 0, 500, true, "1"), tok(" dua", 500, 900, false, "1")], 500));
        let again = l.again();
        assert_eq!(again.len(), RATE as usize * 3 / 2);
        assert_eq!(l.lost_ms, 0);
        l.take(&msg(vec![tok(" dua", 0, 400, true, "1")], 400));
        assert_eq!((l.done[1].start, l.done[1].end, l.done[1].who), (500, 900, 2));
        assert_eq!(l.lines().iter().map(|x| x.who.as_str()).collect::<Vec<_>>(), ["Speaker 1", "Speaker 2"]);
    }

    #[test]
    fn a_shown_turn_names_its_speaker_when_the_voice_changes() {
        let mut l = Live::default();
        l.take(&msg(vec![tok("halo", 0, 400, true, "1"), tok(" ya", 5_000, 5_400, true, "1"), tok(" oke", 5_500, 5_900, true, "2"), tok(" sip", 6_000, 6_300, true, "1")], 6_300));
        // The same voice after a pause: a new line, no label again.
        assert_eq!(l.shown().turns, ["Speaker 1: halo", "ya", "Speaker 2: oke", "Speaker 1: sip"]);
    }

    #[test]
    fn silence_already_settled_is_not_lost_on_a_drop() {
        let mut l = Live::default();
        l.heard(&vec![0; RATE as usize * 2]);
        l.take(&msg(vec![tok("satu", 0, 280, true, "1")], 300));
        assert_eq!(l.again().len(), RATE as usize * 17 / 10);
        assert_eq!(l.lost_ms, 0);
    }

    #[test]
    fn a_long_cut_or_a_full_feed_says_how_much_was_lost() {
        let mut l = Live::default();
        l.heard(&vec![0; MAX_BACKLOG + RATE as usize * 5]);
        l.again();
        assert_eq!(l.lost_ms, 5000);
        assert!(!whole(true, l.lost_ms));
        let mut l = Live::default();
        l.heard(&[0; 1600]);
        l.skipped(RATE as u64 / 2);
        assert_eq!((l.lost_ms, l.heard_ms()), (500, 600));
        assert!(whole(true, l.lost_ms) && !whole(false, 0));
    }

    #[test]
    fn errors_and_the_end_are_told_apart() {
        let mut l = Live::default();
        assert_eq!(l.take(r#"{"tokens":[],"error_code":402,"error_type":"organization_balance_exhausted"}"#), Got::Error { code: 402, kind: "organization_balance_exhausted".into() });
        assert_eq!(l.take(r#"{"tokens":[],"finished":true}"#), Got::Words { fresh: 0, finished: true });
        assert_eq!(l.take("<html>"), Got::Unreadable);
    }

    #[test]
    fn turns_follow_voices_and_pauses_and_the_page_keeps_the_last_few() {
        let mut l = Live::default();
        l.take(&msg(
            vec![
                tok("Rilis", 0, 300, true, "1"),
                tok(" Jumat.", 300, 700, true, "1"),
                tok(" Oke", 900, 1200, true, "2"),
                tok(" lanjut", 5000, 5400, true, "2"),
                tok(" harga?", 5400, 5900, true, "1"),
            ],
            6000,
        ));
        let lines = l.lines();
        assert_eq!(lines.iter().map(|x| (x.t, x.text.as_str())).collect::<Vec<_>>(), [(0.0, "Rilis Jumat."), (0.9, "Oke"), (5.0, "lanjut"), (5.4, "harga?")]);
        let body: Value = serde_json::from_str(&finish_body(6.4, &lines)).unwrap();
        assert_eq!((body["secs"].as_f64(), body["transcript"][1]["who"].as_str(), body["transcript"][3]["t"].as_f64()), (Some(6.0), Some("Speaker 2"), Some(5.4)));
        assert_eq!(l.shown().turns.len(), 4);
        let long = "kata ".repeat(100);
        assert!(tail(&long, 20).starts_with('\u{2026}') && tail(&long, 20).chars().count() <= 21);
        let h = Heard { id: "x".into(), lines, whole: true, lost_ms: 0 };
        assert!(h.usable());
        assert!(!Heard { whole: false, ..h.clone() }.usable() && !Heard { lines: vec![], ..h }.usable());
    }
}
