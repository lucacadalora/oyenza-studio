//! Asking Oyen during a meeting (Meeting notes with Live words): someone
//! who fell behind asks what they missed, and Oyen answers from the words
//! heard so far. The meeting's words so far and the question go to the
//! Oyenza server (`POST /island/notes/:id/ask`); the recording and the live
//! words go on meanwhile. No question means "catch me up".
//!
//! Pure: the call is made in `services::notes_live`.

use crate::notes::{Line, PATH};
use serde_json::{json, Value};

pub const MAX_QUESTION: usize = 300;
/// The answer's lines, as the server keeps them.
pub const MAX_LINES: usize = 6;

pub fn ask_url(base: &str, id: &str) -> String {
    format!("{}{PATH}/{id}/ask", base.trim_end_matches('/'))
}

/// The words so far, the recording's length now, and the question (none:
/// catch me up).
pub fn ask_body(question: &str, secs: f64, lines: &[Line]) -> String {
    let t: Vec<Value> = lines.iter().map(|l| json!({ "t": (l.t * 10.0).round() / 10.0, "who": l.who, "text": l.text })).collect();
    let mut v = json!({ "secs": secs.max(0.0).round(), "transcript": t });
    let q = tidy(question);
    if !q.is_empty() {
        v["question"] = json!(q);
    }
    v.to_string()
}

/// A question as it is sent and shown: one line, no longer than the server takes.
pub fn tidy(question: &str) -> String {
    question.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MAX_QUESTION).collect()
}

/// `{answer: [str]}`: the lines, tidy. None when there is nothing to show.
pub fn parse_answer(body: &str) -> Option<Vec<String>> {
    let v: Value = serde_json::from_str(body).ok()?;
    let lines: Vec<String> = v["answer"].as_array()?.iter().filter_map(|l| l.as_str()).map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|l| !l.is_empty()).take(MAX_LINES).collect();
    (!lines.is_empty()).then_some(lines)
}

/// Why there is no answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// Nothing heard yet to answer from.
    NoWords,
    /// Too many questions in a short while, or the writer is busy.
    Busy,
    /// No answer from the server (the network).
    Offline,
    /// Not on this account, or not offered right now.
    NotOffered,
    Failed,
}

pub fn problem(status: u16, body: &str) -> Problem {
    let e = serde_json::from_str::<Value>(body).ok().and_then(|v| v["error"].as_str().map(str::to_string)).unwrap_or_default();
    match (status, e.as_str()) {
        (_, "empty") => Problem::NoWords,
        (429, _) | (_, "ask_busy" | "ai_busy") => Problem::Busy,
        (401 | 403 | 404 | 409, _) | (_, "paused") => Problem::NotOffered,
        _ => Problem::Failed,
    }
}

impl Problem {
    pub fn line(self) -> &'static str {
        match self {
            Problem::NoWords => "Nothing has been said yet. Ask again once people are talking.",
            Problem::Busy => "Oyen is busy for a moment. Ask again in a minute.",
            Problem::Offline => "No answer came back. Check the internet and ask again; the recording goes on.",
            Problem::NotOffered => "Oyen can't answer during this meeting. He still writes the notes after Stop.",
            Problem::Failed => "Oyen couldn't answer that just now. Ask again; the recording goes on.",
        }
    }
}

/// Where a question stands, for the page.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Ask {
    /// The live words show.
    #[default]
    None,
    /// Asked (empty: catch me up), no answer yet.
    Waiting { question: String },
    /// Answered from the words up to `at` seconds of the recording.
    Answer { question: String, lines: Vec<String>, at: f64 },
    Failed { question: String, why: Problem },
}

impl Ask {
    pub fn question(&self) -> &str {
        match self {
            Ask::None => "",
            Ask::Waiting { question } | Ask::Answer { question, .. } | Ask::Failed { question, .. } => question,
        }
    }

    /// The answer as plain text, for Copy.
    pub fn text(&self) -> Option<String> {
        match self {
            Ask::Answer { question, lines, .. } => {
                let head = if question.is_empty() { "Catch-up".to_string() } else { question.clone() };
                Some(format!("{head}\n\n{}\n", lines.iter().map(|l| format!("- {l}")).collect::<Vec<_>>().join("\n")))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_question_and_the_words_so_far() {
        assert_eq!(ask_url("https://api.oyenza.app/", "m1"), "https://api.oyenza.app/island/notes/m1/ask");
        let lines = [Line { t: 12.34, who: "Speaker 1".into(), text: "Undangannya sudah dikirim.".into() }];
        let v: Value = serde_json::from_str(&ask_body("  siapa yang\nkirim?  ", 187.6, &lines)).unwrap();
        assert_eq!((v["question"].as_str(), v["secs"].as_f64(), v["transcript"][0]["t"].as_f64()), (Some("siapa yang kirim?"), Some(188.0), Some(12.3)));
        // Catch me up: no question at all.
        let v: Value = serde_json::from_str(&ask_body("   ", 5.0, &lines)).unwrap();
        assert!(v.get("question").is_none());
        assert_eq!(tidy(&"a".repeat(400)).len(), MAX_QUESTION);
    }

    #[test]
    fn answers_and_refusals() {
        assert_eq!(parse_answer(r#"{"answer":[" Budget  moved to Q1 ","",3,"Rina sends the deck [12:34]"]}"#), Some(vec!["Budget moved to Q1".to_string(), "Rina sends the deck [12:34]".to_string()]));
        assert_eq!(parse_answer(r#"{"answer":[]}"#), None);
        assert_eq!(parse_answer("oops"), None);
        assert_eq!(parse_answer(&json!({ "answer": vec!["x"; 9] }).to_string()).unwrap().len(), MAX_LINES);
        for (status, body, p) in [
            (400, r#"{"error":"empty"}"#, Problem::NoWords),
            (429, r#"{"error":"ask_busy"}"#, Problem::Busy),
            (503, r#"{"error":"ai_busy"}"#, Problem::Busy),
            (403, r#"{"error":"pro_required"}"#, Problem::NotOffered),
            (404, r#"{"error":"live_off"}"#, Problem::NotOffered),
            (409, r#"{"error":"not_live"}"#, Problem::NotOffered),
            (503, r#"{"error":"paused"}"#, Problem::NotOffered),
            (502, r#"{"error":"ai_failed"}"#, Problem::Failed),
            (500, "", Problem::Failed),
        ] {
            assert_eq!(problem(status, body), p, "{status} {body}");
        }
    }

    #[test]
    fn copy_takes_the_answer_with_its_question() {
        let a = Ask::Answer { question: String::new(), lines: vec!["One".into(), "Two".into()], at: 60.0 };
        assert_eq!(a.text().unwrap(), "Catch-up\n\n- One\n- Two\n");
        assert_eq!(Ask::Waiting { question: "q".into() }.text(), None);
        assert_eq!(Ask::Failed { question: "q".into(), why: Problem::Busy }.question(), "q");
    }
}
