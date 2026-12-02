//! Soniox's live protocol without a network: what is sent, what comes back,
//! and what has to be sent again when a line drops.

use serde_json::{json, Value};

pub const RATE: usize = 16_000;
/// Audio kept for sending again: what Soniox has not made final yet.
pub const MAX_BACKLOG: usize = RATE * 120;

pub fn start_message() -> String {
    json!({
        "model": "stt-rt-v6", "audio_format": "pcm_s16le", "sample_rate": RATE, "num_channels": 1,
        "language_hints": ["id", "en"], "enable_speaker_diarization": true,
    })
    .to_string()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    /// Milliseconds from the start of the meeting.
    pub start: u64,
    pub end: u64,
    /// Counted on across streams: a new stream's labels are new people.
    pub who: u32,
}

#[derive(Debug, PartialEq)]
pub enum Got {
    Words { fresh: Vec<Word>, finished: bool },
    /// The service refused or ended the stream, with its own word for why.
    Error { code: u64, kind: String },
    Unreadable,
}

/// The meeting so far.
#[derive(Default)]
pub struct Live {
    pub done: Vec<Word>,
    pub grey: Vec<Word>,
    /// Where this stream's time 0 is in the meeting.
    base_ms: u64,
    labels: Vec<String>,
    first_label: u32,
    /// Samples not final yet, and the meeting position of the first of them.
    backlog: std::collections::VecDeque<i16>,
    backlog_at: u64,
    /// Up to here in the meeting nothing is waiting any more.
    settled_ms: u64,
    pub lost_ms: u64,
}

fn ms(samples: u64) -> u64 {
    samples * 1000 / RATE as u64
}

impl Live {
    /// Audio on its way out: kept until its words are final.
    pub fn heard(&mut self, pcm: &[i16]) {
        self.backlog.extend(pcm);
        if self.backlog.len() > MAX_BACKLOG {
            let n = self.backlog.len() - MAX_BACKLOG;
            self.backlog.drain(..n);
            self.backlog_at += n as u64;
        }
    }

    /// A line dropped: the audio the next stream starts with.
    pub fn again(&mut self) -> Vec<i16> {
        self.grey.clear();
        let want = self.settled_ms;
        self.trim(want);
        let at = ms(self.backlog_at);
        self.lost_ms += at.saturating_sub(want);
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

    pub fn take(&mut self, body: &str) -> Got {
        let Ok(v) = serde_json::from_str::<Value>(body) else { return Got::Unreadable };
        if let Some(code) = v["error_code"].as_u64() {
            return Got::Error { code, kind: v["error_type"].as_str().unwrap_or("").into() };
        }
        self.grey.clear();
        let mut fresh = Vec::new();
        for t in v["tokens"].as_array().into_iter().flatten() {
            let text = t["text"].as_str().unwrap_or("");
            if text.is_empty() || (text.starts_with('<') && text.ends_with('>')) {
                continue;
            }
            let who = self.who(t["speaker"].as_str().unwrap_or(""));
            let w = Word { text: text.into(), start: self.base_ms + t["start_ms"].as_u64().unwrap_or(0), end: self.base_ms + t["end_ms"].as_u64().unwrap_or(0), who };
            fresh.push(w.clone());
            if t["is_final"].as_bool() == Some(true) { self.done.push(w) } else { self.grey.push(w) }
        }
        // Silence is final too: no words wait in it.
        let heard = self.base_ms + v["final_audio_proc_ms"].as_u64().unwrap_or(0);
        let settled = heard.max(self.done.last().map_or(0, |w| w.end)).min(self.grey.first().map_or(u64::MAX, |w| w.start));
        self.settled_ms = self.settled_ms.max(settled);
        self.trim(self.settled_ms);
        Got::Words { fresh, finished: v["finished"].as_bool() == Some(true) }
    }

    pub fn text(&self) -> String {
        let (mut out, mut who) = (String::new(), 0);
        for w in &self.done {
            if w.who != who {
                who = w.who;
                out += &format!("\n[{who}]");
            }
            out += &w.text;
        }
        out.trim().to_string()
    }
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
    fn grey_words_are_replaced_and_final_ones_stay() {
        let mut l = Live::default();
        l.take(&msg(vec![tok("ha", 0, 200, false, "1")], 0));
        assert_eq!((l.done.len(), l.grey.len()), (0, 1));
        l.take(&msg(vec![tok("halo", 0, 300, true, "1"), tok(" se", 300, 400, false, "1")], 300));
        assert_eq!(l.text(), "[1]halo");
        assert_eq!(l.grey[0].text, " se");
    }

    #[test]
    fn a_dropped_line_starts_again_after_the_last_final_word_with_new_people() {
        let mut l = Live::default();
        l.heard(&vec![7; RATE * 2]);
        l.take(&msg(vec![tok("satu", 0, 500, true, "1"), tok(" dua", 500, 900, false, "1")], 500));
        let again = l.again();
        assert_eq!(again.len(), RATE * 3 / 2);
        assert_eq!(l.lost_ms, 0);
        l.take(&msg(vec![tok(" dua", 0, 400, true, "1")], 400));
        assert_eq!((l.done[1].start, l.done[1].end, l.done[1].who), (500, 900, 2));
    }

    #[test]
    fn silence_already_settled_is_not_lost_on_a_drop() {
        let mut l = Live::default();
        l.heard(&vec![0; RATE * 2]);
        l.take(&msg(vec![tok("satu", 0, 280, true, "1")], 300));
        assert_eq!(l.again().len(), RATE * 17 / 10);
        assert_eq!(l.lost_ms, 0);
    }

    #[test]
    fn a_long_cut_says_how_much_was_lost() {
        let mut l = Live::default();
        l.heard(&vec![0; MAX_BACKLOG + RATE * 5]);
        l.again();
        assert_eq!(l.lost_ms, 5000);
    }

    #[test]
    fn errors_and_the_end_are_told_apart() {
        let mut l = Live::default();
        assert_eq!(l.take(r#"{"tokens":[],"error_code":402,"error_type":"organization_balance_exhausted"}"#), Got::Error { code: 402, kind: "organization_balance_exhausted".into() });
        assert_eq!(l.take(r#"{"tokens":[],"finished":true}"#), Got::Words { fresh: vec![], finished: true });
        assert_eq!(l.take("<html>"), Got::Unreadable);
    }
}
