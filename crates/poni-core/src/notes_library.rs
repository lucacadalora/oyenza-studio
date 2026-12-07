//! The notes saved so far, for the Notes page's list (Meeting notes): each
//! Markdown file in the notes folder is one meeting, named by
//! `notes::file_name` ("2026-10-29 14.05 Launch plan.md"). Nothing else is
//! kept: the folder is the history, so a file the person moves, renames or
//! deletes by hand is simply what the list shows next time it opens.
//!
//! Pure: the folder is read in `services::notes`.

use crate::datetime::{days_from_civil, LocalDateTime, MONTH_SHORT, WEEKDAY_SHORT};

/// How much of a file is read for the list: its title and its line of date
/// and length are the first two lines.
pub const HEAD_BYTES: usize = 400;
/// The list never holds more than this many meetings (the newest).
pub const MAX_ENTRIES: usize = 1000;
pub const MAX_TITLE: usize = 60;

/// One meeting's notes in the list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    /// The Markdown file, whole path.
    pub file: String,
    /// Its name in the folder (the list's order: newest first).
    pub name: String,
    pub started: LocalDateTime,
    pub title: String,
    /// The meeting's length, when the file says it.
    pub mins: Option<u32>,
}

/// "2026-10-29 14.05 Launch plan.md" -> when it started, and "Launch plan".
pub fn parse_name(name: &str) -> Option<(LocalDateTime, String)> {
    let stem = name.strip_suffix(".md")?;
    let b = stem.as_bytes();
    let shape = b.len() >= 16 && b[4] == b'-' && b[7] == b'-' && b[10] == b' ' && b[13] == b'.';
    if !shape || !stem.is_char_boundary(16) {
        return None;
    }
    let n = |a: usize, z: usize| stem.get(a..z)?.parse::<u32>().ok();
    let (year, month, day, hour, minute) = (n(0, 4)?, n(5, 7)?, n(8, 10)?, n(11, 13)?, n(14, 16)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 {
        return None;
    }
    let started = LocalDateTime { year: year as i32, month: month as u8, day: day as u8, hour: hour as u8, minute: minute as u8, second: 0 };
    Some((started, stem[16..].trim().to_string()))
}

/// The title and the length a file's first lines give ("# Title", then
/// "Thu 29 Oct 2026 · 14:05 · 31 min").
pub fn parse_head(head: &str) -> (Option<String>, Option<u32>) {
    let mut lines = head.trim_start_matches('\u{feff}').lines().map(str::trim).filter(|l| !l.is_empty());
    let title = lines.next().and_then(|l| l.strip_prefix("# ")).map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
    let mins = title.as_ref().and_then(|_| lines.next()).and_then(|l| l.rsplit('\u{b7}').next()?.trim().strip_suffix(" min")?.trim().parse().ok());
    (title, mins)
}

/// A file of the notes folder as a meeting: None for one that isn't named
/// as notes are (something else the person keeps there).
pub fn entry(file: &str, name: &str, head: &str) -> Option<Entry> {
    let (started, from_name) = parse_name(name)?;
    let (title, mins) = parse_head(head);
    let title = title.unwrap_or(if from_name.is_empty() { "Meeting".into() } else { from_name });
    Some(Entry { file: file.to_string(), name: name.to_string(), started, title, mins })
}

/// Newest first (the names start with the date and time).
pub fn sort(list: &mut [Entry]) {
    list.sort_by(|a, b| b.name.cmp(&a.name));
}

/// "Today", "Yesterday", "Mon 1 Dec", or "1 Dec 2025" for another year.
pub fn day_label(e: &LocalDateTime, today: &LocalDateTime) -> String {
    let ago = days_from_civil(today.year, today.month, today.day) - days_from_civil(e.year, e.month, e.day);
    let month = MONTH_SHORT[(e.month.clamp(1, 12) - 1) as usize];
    match ago {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        _ if e.year == today.year => format!("{} {} {month}", WEEKDAY_SHORT[e.weekday() as usize % 7], e.day),
        _ => format!("{} {month} {}", e.day, e.year),
    }
}

/// Whether the entry answers what is typed in Search: every word in its
/// title or its date ("dec", "2026-12", "launch plan"), whatever the case.
pub fn matches(e: &Entry, query: &str) -> bool {
    let hay = format!("{} {} {}", e.title, e.name, MONTH_SHORT[(e.started.month.clamp(1, 12) - 1) as usize]).to_lowercase();
    query.to_lowercase().split_whitespace().all(|w| hay.contains(w))
}

/// The file's name under a new title: the date and time stay.
pub fn renamed(e: &Entry, title: &str) -> String {
    crate::notes::file_name(&e.started, title)
}

/// The file's text under a new title: its first "# " line.
pub fn retitled(text: &str, title: &str) -> String {
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let (mark, body) = match text.strip_prefix('\u{feff}') {
        Some(b) => ("\u{feff}", b),
        None => ("", text),
    };
    match body.strip_prefix("# ") {
        Some(rest) => format!("{mark}# {title}{}", rest.find('\n').map_or("", |i| &rest[i..])),
        None => text.to_string(),
    }
}

/// What Copy takes of a file: the notes without the transcript (and
/// without the mark Notepad needs at its start).
pub fn without_transcript(text: &str) -> String {
    let text = text.trim_start_matches('\u{feff}');
    match text.find("\n## Transcript\n") {
        Some(i) => format!("{}\n\n---\nNotes by Oyen, in Oyenza Studio\n", text[..i].trim_end()),
        None => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notes::{file_name, markdown, Line, Notes};

    fn at(y: i32, mo: u8, d: u8, h: u8, mi: u8) -> LocalDateTime {
        LocalDateTime { year: y, month: mo, day: d, hour: h, minute: mi, second: 0 }
    }

    #[test]
    fn a_saved_file_reads_back_as_its_meeting() {
        let started = at(2026, 10, 29, 14, 5);
        let n = Notes { title: "Launch plan: week 2".into(), secs: 1834, summary: vec!["A".into()], transcript: vec![Line { t: 1.0, who: "Speaker 1".into(), text: "Halo".into(), ..Default::default() }], ..Default::default() };
        let name = file_name(&started, &n.title);
        let text = format!("\u{feff}{}", markdown(&n, &started, true));
        let head: String = text.chars().take(HEAD_BYTES).collect();
        let e = entry("/notes/x.md", &name, &head).unwrap();
        // The title comes from the file (the name can't hold a colon).
        assert_eq!((e.title.as_str(), e.mins, e.started), ("Launch plan: week 2", Some(31), started));
        assert_eq!(parse_name(&name).unwrap().1, "Launch plan week 2");
        // Copy leaves the transcript out, the rest as saved.
        let copy = without_transcript(&text);
        assert!(copy.starts_with("# Launch plan: week 2\n") && copy.contains("## Summary") && !copy.contains("Halo") && copy.ends_with("Oyenza Studio\n"));
        assert_eq!(without_transcript("# A\n\nno transcript\n"), "# A\n\nno transcript\n");
    }

    #[test]
    fn other_files_are_left_out_and_odd_ones_still_show() {
        for name in ["readme.md", "2026-10-29 Launch.md", "2026-13-29 14.05 x.md", "2026-10-29 14.05 x.txt", "2026-10-29 24.05 x.md", "éééééééééééééééé.md"] {
            assert_eq!(entry("f", name, "# x"), None, "{name}");
        }
        // A file the person emptied or wrote over: the name says what it is.
        let e = entry("f", "2026-10-29 14.05 Rapat anggaran (2).md", "").unwrap();
        assert_eq!((e.title.as_str(), e.mins), ("Rapat anggaran (2)", None));
        assert_eq!(entry("f", "2026-10-29 14.05.md", "plain words").unwrap().title, "Meeting");
        assert_eq!(parse_head("# T\n\nThu 29 Oct 2026 \u{b7} 14:05 \u{b7} 1 min\n"), (Some("T".into()), Some(1)));
        assert_eq!(parse_head("# T\n\n## Summary"), (Some("T".into()), None));
    }

    #[test]
    fn newest_first_with_days_in_plain_words() {
        let mut list: Vec<Entry> = ["2026-12-01 09.00 A.md", "2026-12-03 15.31 C.md", "2026-12-02 21.40 B.md", "2025-12-31 08.00 Z.md"].iter().map(|n| entry("f", n, "").unwrap()).collect();
        sort(&mut list);
        assert_eq!(list.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), ["C", "B", "A", "Z"]);
        let today = at(2026, 12, 3, 16, 0);
        assert_eq!(list.iter().map(|e| day_label(&e.started, &today)).collect::<Vec<_>>(), ["Today", "Yesterday", "Tue 1 Dec", "31 Dec 2025"]);
    }

    #[test]
    fn search_reads_titles_and_dates() {
        let e = entry("f", "2026-12-02 21.40 Rapat BRI.md", "# Rapat dengan BRI: pembiayaan\n").unwrap();
        for (q, hit) in [("", true), ("bri", true), ("RAPAT pembiayaan", true), ("dec", true), ("2026-12", true), ("zoom", false), ("bri zoom", false)] {
            assert_eq!(matches(&e, q), hit, "{q}");
        }
    }

    #[test]
    fn a_new_title_keeps_the_date_and_the_rest_of_the_file() {
        let e = entry("f", "2026-12-02 21.40 Rapat.md", "").unwrap();
        assert_eq!(renamed(&e, "  Budget: Q1 / plan  "), "2026-12-02 21.40 Budget Q1 plan.md");
        assert_eq!(retitled("\u{feff}# Rapat\n\nTue 2 Dec\n", "Budget:  Q1"), "\u{feff}# Budget: Q1\n\nTue 2 Dec\n");
        assert_eq!(retitled("# Rapat", "B"), "# B");
        assert_eq!(retitled("no title\n", "B"), "no title\n");
    }
}
