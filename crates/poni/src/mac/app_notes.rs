//! Meeting notes on the Mac, as in the Windows app (`../app.rs`): the page
//! and its moments are `poni_core::notes` in `AppState`; the recording and
//! the handing over are the shared `services::notes`, recording the
//! microphone and the Mac's own sound (`mac/services/capture.rs`). A child
//! of `app`, so it reaches the app's state.

use super::App;
use crate::commands::NotesCmd;
use crate::icons::Icon;
use crate::pages::PageKind;
use crate::{paths, services};
use poni_core::geom::palette;
use poni_core::notes::{CaptureIssue, Problem, Reply};

impl App {
    /// Each frame while a meeting is recorded: how loud each source is, for
    /// Oyen's head and the page's bars.
    pub(super) fn notes_tick(&mut self) {
        if let Some(r) = &self.notes_rec {
            (self.st.notes.mic, self.st.notes.pc) = r.levels();
        }
        if let Some((state, words)) = self.notes_live.as_mut().and_then(|l| l.changed()) {
            (self.st.notes.live, self.st.notes.words) = (Some(state), words);
        }
        if let Some(ask) = self.notes_live.as_mut().and_then(|l| l.asked()) {
            self.st.notes.ask = ask;
        }
    }

    /// A press on the Notes page.
    pub(super) fn notes_cmd(&mut self, c: NotesCmd) {
        let now = self.st.now;
        match c {
            NotesCmd::Start => self.notes_start(),
            NotesCmd::Stop => self.notes_stop(),
            NotesCmd::Retry => self.notes_send(None),
            NotesCmd::Discard => {
                self.notes_take = None;
                self.st.ui.notes_kept = false;
                services::notes::clear_audio(None);
                self.st.notes.reset();
                pinfo!("notes: the kept recording was thrown away");
            }
            NotesCmd::Done => self.st.notes.reset(),
            NotesCmd::Mode(mode) => {
                self.st.settings.set_notes_mode(mode);
                self.save_settings();
            }
            NotesCmd::Open => {
                if let Some(last) = &self.st.notes.last {
                    services::open(&last.file);
                }
            }
            NotesCmd::Folder => {
                let dir = paths::notes_dir();
                let _ = std::fs::create_dir_all(&dir);
                services::open(&dir.to_string_lossy());
            }
            NotesCmd::Copy => {
                if let Some(last) = &self.st.notes.last {
                    let md = poni_core::notes::markdown(&last.notes, &last.started, false);
                    services::clipboard::set_text(&md);
                    self.st.ui.notes_note = Some(("Copied".into(), now + 2.0));
                }
            }
            NotesCmd::Ask | NotesCmd::CatchUp => {
                use poni_core::notes_ask::{tidy, Ask, Problem as NoAnswer};
                let question = if c == NotesCmd::Ask { tidy(&std::mem::take(&mut self.st.ui.notes_page.ask)) } else { String::new() };
                self.st.ui.notes_page.answer_scroll = 0.0;
                // The live words' worker answers; without one (they stopped for this meeting) there is nothing to read back.
                if !self.notes_live.as_ref().is_some_and(|l| l.ask(&question)) {
                    self.st.notes.ask = Ask::Failed { question, why: NoAnswer::NotOffered };
                }
            }
            NotesCmd::AskClose => {
                if let Some(l) = &self.notes_live {
                    l.ask_close();
                }
                self.st.notes.ask = Default::default();
            }
            NotesCmd::AskCopy => {
                if let Some(text) = self.st.notes.ask.text() {
                    services::clipboard::set_text(&text);
                    self.st.ui.notes_note = Some(("Copied".into(), now + 2.0));
                }
            }
            NotesCmd::Library(true) => self.st.ui.notes_page.open(),
            NotesCmd::Library(false) => self.st.ui.notes_page.close(),
            NotesCmd::OpenAt(i) => {
                if let Some(e) = self.st.ui.notes_page.at(i) {
                    services::open(&e.file);
                }
            }
            NotesCmd::RevealAt(i) => {
                if let Some(e) = self.st.ui.notes_page.at(i) {
                    services::reveal(&e.file);
                }
            }
            NotesCmd::CopyAt(i) => {
                if let Some(md) = self.st.ui.notes_page.at(i).and_then(services::notes::library_copy) {
                    services::clipboard::set_text(&md);
                    self.st.ui.notes_note = Some(("Copied".into(), now + 2.0));
                }
            }
            NotesCmd::RenameAt(i) => {
                self.st.ui.notes_page.rename(i);
                crate::pages::notes::forget_gone(&mut self.st);
            }
            NotesCmd::DeleteAt(i) => {
                if let Some(file) = self.st.ui.notes_page.at(i).map(|e| e.file.clone()) {
                    if services::trash(&file) {
                        pinfo!("notes: a saved meeting went to the Trash");
                    }
                }
                self.st.ui.notes_page.reload();
                crate::pages::notes::forget_gone(&mut self.st);
            }
            NotesCmd::DeleteLast => {
                self.st.ui.notes_page.binning = false;
                if let Some(file) = self.st.notes.last.as_ref().map(|l| l.file.clone()) {
                    if services::trash(&file) {
                        pinfo!("notes: the notes just saved went to the Trash");
                    } else if std::path::Path::new(&file).exists() {
                        self.st.ui.notes_note = Some(("Couldn't move it to the Trash".into(), now + 4.0));
                    }
                    // Gone (also when it was already taken away by hand): back to Take notes.
                    crate::pages::notes::forget_gone(&mut self.st);
                }
            }
        }
    }

    /// Take notes: the microphone and the Mac's sound start recording.
    fn notes_start(&mut self) {
        // Studio Pro only: the page shows its Pro card instead of the button.
        if self.notes_rec.is_some() || self.st.notes.live() || self.notes_take.is_some() || self.st.studio_pro() == Some(false) {
            return;
        }
        // Whatever an earlier meeting left (the app closed on it) goes first.
        services::notes::clear_audio(None);
        let now = self.st.now;
        let started = self.st.local;
        match services::notes::Recording::start(&paths::notes_audio_dir(), &started, &self.sink) {
            Ok((rec, mic, pc)) => {
                pinfo!("notes: listening (microphone {}, the Mac's sound {})", if mic { "on" } else { "off" }, if pc { "on" } else { "off" });
                self.notes_started = started;
                self.st.notes.started(now, mic, pc);
                // Live words, when the person turned them on: the server says whether they're offered.
                if self.st.settings.notes_live {
                    self.notes_live = services::notes_live::LiveWords::start(services::notes_live::Setup::new(None, poni_core::notes::Lang::Auto, self.st.settings.notes_translation()));
                    if let Some(l) = &self.notes_live {
                        rec.feed(l.feed());
                        self.st.notes.live = Some(Default::default());
                    }
                }
                self.notes_rec = Some(rec);
            }
            Err(issue) => {
                pwarn!("notes: no recording ({issue:?})");
                self.st.ui.notes_kept = false;
                self.st.notes.failed(Problem::Capture(issue));
            }
        }
    }

    /// Stop: the meeting is over, its notes get written.
    pub(super) fn notes_stop(&mut self) {
        let Some(rec) = self.notes_rec.take() else { return };
        // Thrown away below unless the meeting is handed over.
        let live = self.notes_live.take();
        match rec.stop() {
            Ok(take) if take.secs >= 1.0 && !take.parts.is_empty() => {
                self.notes_take = Some(take);
                self.st.ui.notes_kept = true;
                self.notes_send(live);
            }
            Ok(take) => {
                let _ = std::fs::remove_dir_all(&take.dir);
                self.st.ui.notes_kept = false;
                self.st.notes.failed(Problem::NothingHeard);
            }
            Err(issue) => {
                self.st.ui.notes_kept = false;
                self.st.notes.failed(Problem::Capture(if issue == CaptureIssue::MicDenied { issue } else { CaptureIssue::Failed }));
            }
        }
    }

    /// Hand the kept meeting over (again, for Try again: as audio), with its
    /// live words when it had them.
    fn notes_send(&mut self, live: Option<services::notes_live::LiveWords>) {
        let Some(take) = self.notes_take.clone() else { return };
        self.st.notes.stopped(take.parts.len() as u32, take.secs);
        // Heard live: nothing to send but the words, so Oyen is writing already
        // (if the words turn out not to be whole, the parts going up show instead).
        if live.is_some() {
            self.st.notes.reply(poni_core::notes::Reply::Writing, self.st.now);
        }
        let job = services::notes::Job { take, started: self.notes_started, lang: poni_core::notes::Lang::Auto, translate: self.st.settings.notes_translation(), api: None, out: paths::notes_dir(), live };
        services::notes::send(job, &self.sink);
    }

    /// The meeting on its way: how far, the notes saved, or what went wrong.
    /// With the island closed, the end of it shows as a notice.
    pub(super) fn notes_reply(&mut self, r: Reply) {
        if !self.st.notes_on() {
            return;
        }
        let now = self.st.now;
        let end = match &r {
            Reply::Saved(s) => Some(("Your notes are ready".to_string(), s.notes.title.clone(), true)),
            Reply::Failed(p) => Some((p.title().to_string(), "Open Notes to try again".to_string(), false)),
            _ => None,
        };
        let saved = matches!(r, Reply::Saved(_));
        self.st.notes.reply(r, now);
        if saved {
            self.notes_take = None;
            self.st.ui.notes_kept = false;
            self.st.ui.notes_saved_at = now;
            // All notes is open: the meeting's row gives way to its file.
            if self.st.ui.notes_page.library {
                self.st.ui.notes_page.reload();
            }
        }
        if let Some((title, subtitle, good)) = end {
            if !(self.expanded && self.st.page == PageKind::Notes) {
                let color = if good { crate::oyen::ORANGE } else { palette::TEXT_DIM };
                self.st.notify(Icon::Notes, color, title, subtitle, 8.0, Some(crate::state::NoticeAction::OpenPage(PageKind::Notes)));
            }
        }
    }

    /// The recording stopped by itself (the longest meeting taken, or the
    /// disk): what was heard is handed over.
    pub(super) fn notes_stopped(&mut self, issue: CaptureIssue) {
        pwarn!("notes: the recording stopped by itself ({issue:?})");
        self.notes_stop();
    }

    /// A meeting the app closed on before its notes were saved: its
    /// recording waits on the page for Write it up or Throw away.
    pub(super) fn notes_restore(&mut self) {
        if let Some((take, started)) = services::notes::kept() {
            pinfo!("notes: a meeting of {:.0} s from before wasn't written up; it's kept", take.secs);
            self.notes_started = started;
            self.st.notes.secs = take.secs;
            self.notes_take = Some(take);
            self.st.ui.notes_kept = true;
            self.st.notes.failed(Problem::Unfinished);
        }
    }

    /// The add-on switched off: a recording stops, its audio goes, and the
    /// page forgets the meeting.
    pub(super) fn notes_off(&mut self) {
        drop(self.notes_live.take());
        drop(self.notes_rec.take());
        self.notes_take = None;
        services::notes::clear_audio(None);
        self.st.notes = Default::default();
        self.st.ui.notes_kept = false;
    }
}
