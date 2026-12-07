//! Notes page, the Meeting notes add-on's (off until switched on; Windows):
//! one click and Oyen listens to a meeting, then the Oyenza account writes
//! its notes (`poni_core::notes`).
//!
//! - Signed out: the Oyenza sign-in card, saying what the notes do.
//! - Signed in without Studio Pro (the server's word, `GET /island/pro`):
//!   what the notes do and that they're part of Pro; nothing records.
//!   "Have a voucher?" opens the account's page in the browser, where one
//!   is used (`Command::OpenAccount`); Pro shows here as they come back.
//! - Before a meeting: Oyen beside the record button, what he hears (the
//!   microphone and the PC's own sound: a call in Meet, Zoom or Teams, with
//!   no bot joining it), and the notes saved last with Open.
//! - All notes, in the same corner of every state but listening: every
//!   meeting saved in the notes folder, newest first
//!   (`poni_core::notes_library`), with Search; a row opens its file, and
//!   under the pointer it can be copied, shown in its folder, given a new
//!   title or moved to the bin. A meeting on its way (going up, being
//!   written, or kept after something went wrong) is the row on top, and
//!   takes the page back to it. The folder is read when the list opens,
//!   and again when a meeting's notes are saved.
//! - Listening: his head lifts with the voices, the time under him, a bar
//!   for each source, and Stop. With Live words (the person's choice on
//!   the page before a meeting: Notes only until they pick another), the
//!   words show under the bars as people talk (`poni_core::notes_live`):
//!   final ones in white, ones that may still change in grey, the newest
//!   at the bottom. With Live translation each Chinese sentence stands
//!   small and dim over its English, which is the line to read. Only
//!   here: the closed island never shows words. Under them,
//!   a line to ask Oyen about the meeting so far and Catch me up, for
//!   someone who fell behind (`poni_core::notes_ask`): his answer takes
//!   the words' place until Back, and he keeps listening meanwhile.
//! - After Stop: the meeting going up, then Oyen writing.
//! - The notes: the title, the summary's first lines, how many action
//!   items, and Open, Copy, the folder, the bin (it asks once) and Done.
//! - What went wrong, in plain words, with Try again while the recording
//!   is kept.
//!
//! The page only draws and asks (`Command::Notes`); the app runs the
//! recording and the handing over (`services::notes`). It moves while Oyen
//! listens or writes, and rests otherwise.

use crate::commands::{Command, NotesCmd};
use crate::gfx::{TextStyle, Weight};
use crate::icons::Icon;
use crate::oyen::{self, Coach as Oyen};
use crate::state::{AppState, OyenzaLink};
use crate::ui::{wid, wid_n, PillStyle, Ui, PILL_GAP, PILL_SMALL};
use poni_core::datetime::LocalDateTime;
use poni_core::geom::{palette, Color, Point, Rect};
use poni_core::notes::{fmt_length, CaptureIssue, Phase, Problem};
use poni_core::notes_ask::{Ask, MAX_QUESTION};
use poni_core::notes_library::{self as lib, Entry};
use poni_core::notes_live::{ends_sentence, Off as LiveOff, Shown, State as LiveState};
use poni_core::settings::NotesMode;

/// Every state is this tall, so the island never jumps between them.
const HEIGHT: f32 = 180.0;
/// Signed out: the Oyenza sign-in card's height.
const SIGNED_OUT_H: f32 = 156.0;
/// Oyen's column, and the gap to the right one.
const LEFT_W: f32 = 150.0;
const COL_GAP: f32 = 18.0;
const HEAD_W: f32 = 84.0;
const HEAD_Y: f32 = 46.0;
const BUTTON_R: f32 = 24.0;
const BUTTON_Y: f32 = 124.0;
/// The level bars' rows (closer together above live words).
const BAR_H: f32 = 6.0;
const METER_ROW: f32 = 26.0;
const METER_ROW_LIVE: f32 = 20.0;
/// Oyen's orange: the page's accent in every theme.
const ACCENT: Color = oyen::ORANGE;
const REC: Color = palette::RED;
const MIC_SETTINGS: &str =
    if cfg!(target_os = "macos") { "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone" } else { "ms-settings:privacy-microphone" };
/// What the computer's own sound is called on this one.
const OWN_SOUND: &str = if cfg!(target_os = "macos") { "the Mac's sound" } else { "the PC's sound" };
/// The list of saved notes is taller: six rows under its search line.
const LIB_HEIGHT: f32 = 236.0;
const LIB_TOP: f32 = 40.0;
const LIB_ROW: f32 = 32.0;
/// A row's date and time, and its length at the far end.
const WHEN_W: f32 = 128.0;
const MINS_W: f32 = 56.0;
const ROW_BUTTON: f32 = 26.0;
/// The line to ask Oyen on, under the live words.
const ASK_H: f32 = 28.0;
/// Between a translated meeting's turns: each is two lines that belong together.
const PAIR_GAP: f32 = 6.0;
/// How a meeting is heard, as the page before a meeting offers it.
const MODES: [(NotesMode, &str); 3] = [(NotesMode::AfterStop, "Notes only"), (NotesMode::Words, "Live words"), (NotesMode::Translation, "Live translation")];
/// Where a deleted file goes on this computer.
const BIN: &str = if cfg!(target_os = "macos") { "Trash" } else { "Recycle Bin" };
const SIGN_IN_TITLE: &str = "Meeting notes by Oyen";
const SIGN_IN_BODY: &str = "One click and Oyen listens to your meeting, Meet, Zoom, Teams or in the room, then writes the notes and the transcript. Sign in to Oyenza to start.";

/// What the page keeps between frames: the list of saved notes while it
/// shows, and the question being typed while Oyen listens.
#[derive(Clone, Debug, Default)]
pub struct NotesUi {
    /// All notes is open.
    pub library: bool,
    /// The meetings in the notes folder, newest first, as last read.
    pub list: Vec<Entry>,
    pub query: String,
    pub scroll: f32,
    /// The row being given a new title (its place in `list`), and the title typed.
    pub renaming: Option<(u16, String)>,
    /// The row asked about before it goes to the bin.
    pub deleting: Option<u16>,
    /// The notes just saved are asked about before they go to the bin.
    pub binning: bool,
    /// The question to Oyen, and how far his answer is scrolled.
    pub ask: String,
    pub answer_scroll: f32,
}

impl NotesUi {
    /// All notes opens: the folder is read now.
    pub fn open(&mut self) {
        (self.library, self.scroll) = (true, 0.0);
        self.query.clear();
        self.reload();
    }

    pub fn close(&mut self) {
        *self = NotesUi { ask: std::mem::take(&mut self.ask), ..Default::default() };
    }

    /// The folder again, after a file changed.
    pub fn reload(&mut self) {
        self.list = crate::services::notes::library(&crate::paths::notes_dir());
        (self.renaming, self.deleting) = (None, None);
    }

    pub fn at(&self, i: u16) -> Option<&Entry> {
        self.list.get(i as usize)
    }

    /// The title typed for row `i` goes into its file and its name.
    pub fn rename(&mut self, i: u16) {
        let title = self.renaming.take().filter(|(n, _)| *n == i).map(|(_, t)| t).unwrap_or_default();
        if let Some(e) = self.at(i).filter(|e| !title.trim().is_empty() && e.title != title.trim()) {
            crate::services::notes::library_rename(e, &title);
        }
        self.reload();
    }
}

/// The notes saved last are forgotten once their file is gone (moved to
/// the bin or given a new name from the list); the page showing them goes
/// back to Take notes.
pub fn forget_gone(st: &mut AppState) {
    if st.notes.last.as_ref().is_some_and(|l| !std::path::Path::new(&l.file).exists()) {
        st.notes.last = None;
        if st.notes.phase == Phase::Ready {
            st.notes.reset();
        }
    }
}

/// All notes shows: any time but while Oyen listens (Stop is on his page).
fn library_shows(st: &AppState) -> bool {
    st.ui.notes_page.library && !st.notes.listening() && (st.studio_pro() != Some(false) || st.notes.phase != Phase::Idle || st.ui.notes_kept)
}

pub fn height(st: &AppState) -> f32 {
    if !(signed_in(st) || st.notes.live()) {
        SIGNED_OUT_H
    } else if library_shows(st) {
        LIB_HEIGHT
    } else {
        HEIGHT
    }
}

/// The time under Oyen moves on each second while he listens.
pub fn next_wake(st: &AppState) -> Option<f64> {
    st.notes.next_second(st.now).map(|b| st.now + b)
}

fn signed_in(st: &AppState) -> bool {
    matches!(st.oyenza.link, OyenzaLink::Connected { .. })
}

pub fn draw(ui: &mut Ui, st: &mut AppState, area: Rect) {
    if !signed_in(st) && !st.notes.live() {
        let card = Rect::new(area.x, area.y, area.w, SIGNED_OUT_H);
        super::oyenza::sign_in_card(ui, st, card, SIGN_IN_TITLE, SIGN_IN_BODY, "notes.sign-in");
        return;
    }
    // Without Pro nothing records (a meeting under way, or kept, still finishes:
    // the server says if it can't write it up).
    if st.studio_pro() == Some(false) && st.notes.phase == Phase::Idle && !st.ui.notes_kept {
        draw_pro(ui, st, Rect::new(area.x, area.y, area.w, HEIGHT));
        return;
    }
    // A meeting started with the list open: Oyen's page, with Stop.
    if st.notes.listening() && st.ui.notes_page.library {
        st.ui.notes_page.close();
    }
    if st.notes.phase != Phase::Ready {
        st.ui.notes_page.binning = false;
    }
    if library_shows(st) {
        draw_library(ui, st, Rect::new(area.x, area.y, area.w, LIB_HEIGHT));
        return;
    }
    // Fixed layout height: the island's spring may still be opening.
    let area = Rect::new(area.x, area.y, area.w, HEIGHT);
    let left = Rect::new(area.x, area.y, LEFT_W, area.h);
    let right = Rect::new(area.x + LEFT_W + COL_GAP, area.y, (area.w - LEFT_W - COL_GAP).max(0.0), area.h);
    let phase = st.notes.phase.clone();
    let at = Point::new(left.center().x, left.y + HEAD_Y);
    let what = match &phase {
        Phase::Listening { .. } => Oyen::Listen { level: st.notes.mic.max(st.notes.pc) },
        Phase::Sending { .. } | Phase::Writing { .. } => Oyen::Write,
        Phase::Ready => Oyen::Logged { since: st.ui.notes_saved_at },
        Phase::Failed(_) => Oyen::Sorry { since: f64::NEG_INFINITY },
        Phase::Idle => Oyen::Rest { look: look(ui, at, area) },
    };
    if oyen::coach(ui.c, at, HEAD_W, ui.now, what) {
        ui.request_live();
    }
    draw_button(ui, st, &phase, Point::new(left.center().x, left.y + BUTTON_Y));
    // All notes keeps its corner in every state but listening; each state's
    // first line stops short of it.
    let all = if matches!(phase, Phase::Listening { .. }) { 0.0 } else { draw_all_notes(ui, st, right) + 10.0 };
    match phase {
        Phase::Idle => draw_idle(ui, st, right, all),
        Phase::Listening { .. } => draw_listening(ui, st, right),
        Phase::Sending { sent, parts } => draw_sending(ui, right, sent, parts, all),
        Phase::Writing { since } => draw_writing(ui, st, right, since, all),
        Phase::Ready => draw_ready(ui, st, right, all),
        Phase::Failed(p) => draw_failed(ui, st, right, p, all),
    }
}

/// All notes, in the top corner of the right column: every meeting saved
/// so far and the one on its way. Its width.
fn draw_all_notes(ui: &mut Ui, st: &mut AppState, right: Rect) -> f32 {
    let w = ui.pill_width("All notes", true, true);
    let col = right.w.min(420.0);
    if ui.pill(wid("notes.all"), Rect::new(right.x + col - w, right.y, w, PILL_SMALL), "All notes", Some(Icon::Notes), PillStyle::Utility).clicked {
        st.cmd(Command::Notes(NotesCmd::Library(true)));
    }
    w
}

/// Signed in without Studio Pro: Oyen, what the notes do, and that they're
/// part of Pro (in early access: there is nothing to buy yet), with where
/// a voucher is used.
fn draw_pro(ui: &mut Ui, st: &mut AppState, area: Rect) {
    let left = Rect::new(area.x, area.y, LEFT_W, area.h);
    let at = Point::new(left.center().x, left.y + HEAD_Y);
    if oyen::coach(ui.c, at, HEAD_W, ui.now, Oyen::Rest { look: look(ui, at, area) }) {
        ui.request_live();
    }
    let tag = Rect::new(left.center().x - 22.0, left.y + BUTTON_Y - 11.0, 44.0, 22.0);
    ui.c.fill_rrect(tag, 11.0, ACCENT.with_alpha(0.2));
    ui.c.text("PRO", tag, &TextStyle::caption().weight(Weight::Bold).center().color(ACCENT));
    let r = Rect::new(area.x + LEFT_W + COL_GAP, area.y + 4.0, (area.w - LEFT_W - COL_GAP).max(0.0).min(420.0), area.h);
    let y = headline(ui, r, "Meeting notes are part of Studio Pro");
    let body = "One click and Oyen listens to your meeting, Meet, Zoom, Teams or in the room, then writes the notes and the whole transcript. Studio Pro is in early access, so it isn't on this account yet.";
    let y = para(ui, Rect::new(r.x, y + 6.0, r.w, 80.0), body, palette::TEXT_DIM) + 10.0;
    let voucher = super::addons::VOUCHER;
    let w = ui.pill_width(voucher, true, true);
    if ui.pill(wid("notes.voucher"), Rect::new(r.x, y, w, PILL_SMALL), voucher, Some(Icon::Open), PillStyle::Primary(ACCENT)).clicked {
        st.cmd(Command::OpenAccount);
    }
    // The account the voucher has to be used with, beside the button.
    if let OyenzaLink::Connected { account } = &st.oyenza.link {
        let x = r.x + w + 12.0;
        ui.c.text(&format!("Signed in as {account}"), Rect::new(x, y, (r.right() - x).max(0.0), PILL_SMALL), &TextStyle::footnote().color(palette::TEXT_FAINT));
    }
}

/// Where the pointer is beside Oyen (-1 .. 1) while it's over the page.
fn look(ui: &Ui, at: Point, page: Rect) -> Option<f32> {
    ui.input.mouse.filter(|m| page.contains(*m)).map(|m| ((m.x - at.x) / 220.0).clamp(-1.0, 1.0))
}

/// The round button under Oyen: record (Take notes), Stop while listening,
/// faint while the notes are on their way. Its line under it.
fn draw_button(ui: &mut Ui, st: &mut AppState, phase: &Phase, c: Point) {
    let listening = matches!(phase, Phase::Listening { .. });
    // A kept recording waits for Try again or Throw away before a new one.
    let busy = matches!(phase, Phase::Sending { .. } | Phase::Writing { .. }) || (matches!(phase, Phase::Failed(_)) && st.ui.notes_kept);
    let r = Rect::from_center(c, 2.0 * BUTTON_R, 2.0 * BUTTON_R);
    let resp = if busy { Default::default() } else { ui.button(wid("notes.button"), r) };
    let lift = |col: Color| if resp.pressed { Color::lerp(col, Color::white(1.0), 0.2) } else if resp.hovered { Color::lerp(col, Color::white(1.0), 0.1) } else { col };
    let under = Rect::new(c.x - 70.0, c.y + BUTTON_R + 8.0, 140.0, 18.0);
    if listening {
        let level = st.notes.mic.max(st.notes.pc).clamp(0.0, 1.0);
        ui.c.fill_circle(c, BUTTON_R + 4.0 + 10.0 * level, REC.with_alpha(0.22));
        ui.c.fill_circle(c, BUTTON_R, lift(REC));
        ui.c.icon(Icon::Stop, Rect::from_center(c, 20.0, 20.0), palette::ON_ACCENT);
        let t = fmt_length(st.notes.elapsed(st.now));
        ui.c.text(&t, under, &TextStyle::body().weight(Weight::Semibold).tabular().center().color(REC));
        if resp.clicked {
            st.cmd(Command::Notes(NotesCmd::Stop));
        }
        return;
    }
    let fill = if busy { palette::SURFACE } else { REC };
    ui.c.fill_circle(c, BUTTON_R, lift(fill));
    ui.c.fill_circle(c, 8.0, if busy { palette::TEXT_FAINT } else { palette::ON_ACCENT });
    let line = match phase {
        Phase::Sending { .. } | Phase::Writing { .. } => "Taking notes\u{2026}",
        _ if busy => "Recording kept",
        _ => "Take notes",
    };
    ui.c.text(line, under, &TextStyle::footnote().weight(Weight::Semibold).center().color(if busy { palette::TEXT_FAINT } else { palette::TEXT }));
    if resp.clicked {
        st.cmd(Command::Notes(NotesCmd::Start));
    }
}

fn headline(ui: &mut Ui, r: Rect, text: &str) -> f32 {
    let st = TextStyle::headline().wrap().top();
    let (_, h) = ui.c.measure(text, &st, r.w);
    ui.c.text(text, Rect::new(r.x, r.y, r.w, h + 1.0), &st);
    r.y + h
}

fn para(ui: &mut Ui, r: Rect, text: &str, color: Color) -> f32 {
    let st = TextStyle::footnote().color(color).wrap().top();
    let (_, h) = ui.c.measure(text, &st, r.w);
    ui.c.text(text, Rect::new(r.x, r.y, r.w, h + 1.0), &st);
    r.y + h
}

/// Capsules left to right from (`x`, `y`): each one's click, in order.
fn buttons(ui: &mut Ui, x: f32, y: f32, list: &[(&str, &str, Option<Icon>, PillStyle)]) -> Vec<bool> {
    let mut x = x;
    list.iter()
        .map(|(id, label, icon, style)| {
            let w = ui.pill_width(label, icon.is_some(), true);
            let clicked = ui.pill(wid(id), Rect::new(x, y, w, PILL_SMALL), label, *icon, *style).clicked;
            x += w + PILL_GAP;
            clicked
        })
        .collect()
}

fn draw_idle(ui: &mut Ui, st: &mut AppState, r: Rect, all: f32) {
    let r = Rect::new(r.x, r.y + 4.0, r.w.min(420.0), r.h);
    let y = headline(ui, Rect::new(r.x, r.y, r.w - all, r.h), "Oyen takes your meeting notes");
    let body = if cfg!(target_os = "macos") {
        "He listens to your microphone and your Mac's sound, so a call in Meet, Zoom or Teams is heard with no bot joining. Stop when it's over: the notes and the transcript are saved to Documents \u{203a} Oyenza Studio \u{203a} Notes."
    } else {
        "He listens to your microphone and your PC's sound, so a call in Meet, Zoom or Teams is heard with no bot joining. Stop when it's over: the notes and the transcript are saved to Documents \u{203a} Oyenza Studio \u{203a} Notes."
    };
    // The whole width, so clear of All notes above it.
    let y = para(ui, Rect::new(r.x, y + 12.0, r.w, 80.0), body, palette::TEXT_DIM);
    // How the next meeting is heard: the person's own choice, and under it
    // what that one does and where the sound goes with it.
    let mode = st.settings.notes_mode();
    let sel = MODES.iter().position(|(m, _)| *m == mode).unwrap_or(0);
    let names = MODES.map(|(_, name)| name);
    if let Some(i) = super::settings::picker(ui, "notes.mode", r.x, y + 8.0, PILL_SMALL, &names, sel) {
        st.cmd(Command::Notes(NotesCmd::Mode(MODES[i].0)));
    }
    let says = match mode {
        NotesMode::AfterStop => "Oyen writes the notes and the transcript when you stop.",
        NotesMode::Words => "See the words as people talk. The sound goes to Jatevo AI's audio API during the meeting.",
        NotesMode::Translation => "Chinese shows in English as people talk, and the notes are in English. The sound goes to Jatevo AI's audio API during the meeting.",
    };
    let cap = TextStyle::caption().color(palette::TEXT_FAINT).wrap().top();
    let y = y + 8.0 + PILL_SMALL + 5.0;
    let (_, h) = ui.c.measure(says, &cap, r.w);
    ui.c.text(says, Rect::new(r.x, y, r.w, h + 1.0), &cap);
    let y = y + h;
    let foot = Rect::new(r.x, r.bottom() - PILL_SMALL - 6.0, r.w, PILL_SMALL);
    // Only what the line shows: a meeting's transcript can run to thousands of lines.
    let last = st.notes.last.as_ref().map(|l| (l.notes.title.clone(), l.notes.secs));
    match last {
        Some((title, secs)) => {
            let line = format!("Last: {title} \u{b7} {} min", (secs as f32 / 60.0).round().max(1.0));
            let w = ui.pill_width("Open", true, true);
            let text = Rect::new(foot.x, foot.y, (foot.w - w - 10.0).max(0.0), foot.h);
            ui.c.clip(text);
            ui.c.text(&line, text, &TextStyle::footnote().color(palette::TEXT_DIM));
            ui.c.unclip();
            if ui.pill(wid("notes.open-last"), Rect::new(foot.right() - w, foot.y, w, PILL_SMALL), "Open", Some(Icon::Open), PillStyle::Utility).clicked {
                st.cmd(Command::Notes(NotesCmd::Open));
            }
        }
        None => {
            para(ui, Rect::new(r.x, (y + 10.0).max(foot.y + 6.0), foot.w, 30.0), "Let people know you're taking notes.", palette::TEXT_FAINT);
        }
    }
}

// ---------------------------------------------------------------- all notes

/// Every meeting saved so far: back, Search and the folder on top, then
/// the list, newest first.
fn draw_library(ui: &mut Ui, st: &mut AppState, area: Rect) {
    let back = "\u{2039} Back";
    let back_w = ui.pill_width(back, false, true);
    if ui.pill(wid("notes.lib-back"), Rect::new(area.x, area.y + 2.0, back_w, PILL_SMALL), back, None, PillStyle::Utility).clicked {
        ui.blur();
        st.cmd(Command::Notes(NotesCmd::Library(false)));
    }
    // "Copied" takes the folder button's place for its moment.
    let copied = st.ui.notes_note.as_ref().is_some_and(|(_, until)| ui.now < *until);
    let (label, icon, style) = if copied { ("Copied", Icon::Check, PillStyle::Primary(ACCENT)) } else { ("Folder", Icon::Folder, PillStyle::Utility) };
    let folder_w = ui.pill_width("Folder", true, true).max(ui.pill_width("Copied", true, true));
    if ui.pill(wid("notes.lib-folder"), Rect::new(area.right() - folder_w, area.y + 2.0, folder_w, PILL_SMALL), label, Some(icon), style).clicked {
        st.cmd(Command::Notes(NotesCmd::Folder));
    }
    let total = st.ui.notes_page.list.len();
    let hint = match total {
        0 => "Search".to_string(),
        1 => "Search 1 meeting".to_string(),
        n => format!("Search {n} meetings"),
    };
    let field = Rect::new(area.x + back_w + 10.0, area.y, (area.w - back_w - folder_w - 20.0).max(0.0), 32.0);
    if ui.text_input_row(wid("notes.search"), field, &mut st.ui.notes_page.query, &hint, 60, ACCENT, Some(Icon::Search)).changed {
        let p = &mut st.ui.notes_page;
        (p.scroll, p.renaming, p.deleting) = (0.0, None, None);
    }

    let mut view = Rect::new(area.x, area.y + LIB_TOP, area.w, LIB_HEIGHT - LIB_TOP);
    // A meeting on its way stays on top while nothing is searched: its row
    // takes the page back to it.
    if st.ui.notes_page.query.trim().is_empty() {
        if let Some((when, line)) = under_way(st) {
            if draw_under_way(ui, st, Rect::new(view.x, view.y, view.w, LIB_ROW), when, &line) {
                ui.blur();
                st.cmd(Command::Notes(NotesCmd::Library(false)));
            }
            view = Rect::new(view.x, view.y + LIB_ROW, view.w, view.h - LIB_ROW);
        }
    }
    let shown: Vec<u16> = st.ui.notes_page.list.iter().enumerate().filter(|(_, e)| lib::matches(e, &st.ui.notes_page.query)).map(|(i, _)| i as u16).collect();
    if shown.is_empty() {
        let (title, hint) = if total == 0 { ("No notes yet", "Take notes in a meeting and they are kept here") } else { ("Nothing matches", "Try a word from the title, or a date like 2026-12") };
        super::empty_state(ui, view, Icon::Notes, title, hint);
        return;
    }
    let max_scroll = (shown.len() as f32 * LIB_ROW - view.h).max(0.0);
    let notches = ui.wheel_in(view);
    let p = &mut st.ui.notes_page;
    p.scroll = (p.scroll - notches * LIB_ROW * 2.0).clamp(0.0, max_scroll);
    let scroll = p.scroll;
    // A row half under the top line takes no press meant for Search.
    let active = ui.hovered(view);
    let today = st.local;
    let mut cmd = None;
    ui.c.clip(view);
    for (n, &i) in shown.iter().enumerate().skip((scroll / LIB_ROW) as usize) {
        let y = view.y + n as f32 * LIB_ROW - scroll;
        if y >= view.bottom() {
            break;
        }
        let Some(e) = st.ui.notes_page.at(i).cloned() else { continue };
        cmd = draw_entry(ui, st, Rect::new(view.x, y, view.w, LIB_ROW), active, i, &e, &today).or(cmd);
    }
    ui.c.unclip();
    if max_scroll > 0.0 {
        // Where the list stands, down its edge.
        let h = (view.h * view.h / (shown.len() as f32 * LIB_ROW)).max(18.0);
        let y = view.y + (view.h - h) * scroll / max_scroll;
        ui.c.fill_rrect(Rect::new(view.right() - 3.0, y, 3.0, h), 1.5, Color::white(0.16));
    }
    if let Some(c) = cmd {
        st.cmd(Command::Notes(c));
    }
}

/// The meeting that isn't in the folder yet, for the list's first row:
/// "Now" and what is being done with it, or that its recording is kept and
/// why (the page behind the list has Try again and Throw away).
fn under_way(st: &AppState) -> Option<(&'static str, String)> {
    match &st.notes.phase {
        Phase::Sending { sent, parts } if *parts > 1 => Some(("Now", format!("Sending the meeting to Oyen \u{b7} part {} of {parts}", (sent + 1).min(*parts)))),
        Phase::Sending { .. } => Some(("Now", "Sending the meeting to Oyen".into())),
        Phase::Writing { .. } => Some(("Now", "Oyen is writing these notes\u{2026}".into())),
        Phase::Failed(p) if st.ui.notes_kept => Some(("Recording kept", p.title().to_string())),
        _ => None,
    }
}

/// That row: a dot in Oyen's orange while the notes are on their way (grey
/// for a recording that waits), the line, and the meeting's length. True
/// when it was pressed.
fn draw_under_way(ui: &mut Ui, st: &AppState, row: Rect, when: &str, line: &str) -> bool {
    let inner = Rect::new(row.x, row.y + 1.0, row.w - 8.0, row.h - 2.0);
    let resp = ui.button(wid("notes.row-now"), inner);
    if resp.hovered || resp.pressed {
        ui.c.fill_rrect(inner, 9.0, palette::SURFACE);
    }
    let going = st.notes.live();
    let tint = if going { ACCENT } else { palette::TEXT_DIM };
    ui.c.fill_circle(Point::new(inner.x + 14.0, row.center().y), 3.5, tint);
    ui.c.text(when, Rect::new(inner.x + 24.0, row.y, WHEN_W - 14.0, row.h), &TextStyle::footnote().weight(Weight::Semibold).color(tint));
    let x = inner.x + 10.0 + WHEN_W + 8.0;
    let right = inner.right() - 4.0;
    let title = Rect::new(x, row.y, (right - MINS_W - 8.0 - x).max(0.0), row.h);
    ui.c.clip(title);
    ui.c.text(line, title, &TextStyle::footnote().weight(Weight::Semibold));
    ui.c.unclip();
    if st.notes.secs > 0.0 {
        let mins = (st.notes.secs / 60.0).round().max(1.0);
        ui.c.text(&format!("{mins} min"), Rect::new(right - MINS_W, row.y, MINS_W, row.h), &TextStyle::footnote().tabular().right().color(palette::TEXT_FAINT));
    }
    resp.clicked
}

/// One meeting's row: when, its title, its length. A press opens the
/// file; under the pointer the length gives way to Copy, the folder, a
/// new title and the bin. A new title is typed in the row, and the bin
/// asks once, in the row.
fn draw_entry(ui: &mut Ui, st: &mut AppState, row: Rect, active: bool, i: u16, e: &Entry, today: &LocalDateTime) -> Option<NotesCmd> {
    let inner = Rect::new(row.x, row.y + 1.0, row.w - 8.0, row.h - 2.0);
    let renaming = matches!(&st.ui.notes_page.renaming, Some((n, _)) if *n == i);
    let deleting = st.ui.notes_page.deleting == Some(i);
    let hovered = active && ui.hovered(inner);
    if hovered || renaming || deleting {
        ui.c.fill_rrect(inner, 9.0, palette::SURFACE);
    }
    let when = format!("{} \u{b7} {:02}:{:02}", lib::day_label(&e.started, today), e.started.hour, e.started.minute);
    ui.c.text(&when, Rect::new(inner.x + 10.0, row.y, WHEN_W, row.h), &TextStyle::footnote().tabular().color(palette::TEXT_DIM));
    let x = inner.x + 10.0 + WHEN_W + 8.0;
    let right = inner.right() - 4.0;
    let by = row.y + (row.h - ROW_BUTTON) / 2.0;
    let title_st = TextStyle::footnote().weight(Weight::Semibold);
    if renaming {
        let (save_w, cancel_w) = (ui.pill_width("Save", false, true), ui.pill_width("Cancel", false, true));
        let field = Rect::new(x - 10.0, by, (right - save_w - cancel_w - 2.0 * PILL_GAP - x + 10.0).max(40.0), ROW_BUTTON);
        let mut buf = st.ui.notes_page.renaming.take().map(|(_, t)| t).unwrap_or_default();
        let typed = ui.text_input(wid("notes.rename"), field, &mut buf, "Title", lib::MAX_TITLE);
        let save = ui.pill(wid("notes.rename-save"), Rect::new(right - cancel_w - PILL_GAP - save_w, by, save_w, ROW_BUTTON), "Save", None, PillStyle::Primary(ACCENT)).clicked;
        let cancel = ui.pill(wid("notes.rename-cancel"), Rect::new(right - cancel_w, by, cancel_w, ROW_BUTTON), "Cancel", None, PillStyle::Utility).clicked;
        if cancel || typed.cancelled {
            ui.blur();
            return None;
        }
        st.ui.notes_page.renaming = Some((i, buf));
        if save || typed.submitted {
            ui.blur();
            return Some(NotesCmd::RenameAt(i));
        }
        return None;
    }
    if deleting {
        let ask = format!("Move to {BIN}?");
        let (move_w, keep_w) = (ui.pill_width("Move", true, true), ui.pill_width("Keep", false, true));
        let ask_w = ui.c.measure(&ask, &TextStyle::footnote(), 300.0).0 + 2.0;
        let acts = right - keep_w - PILL_GAP - move_w - 10.0 - ask_w;
        let title = Rect::new(x, row.y, (acts - 8.0 - x).max(0.0), row.h);
        ui.c.clip(title);
        ui.c.text(&e.title, title, &title_st);
        ui.c.unclip();
        ui.c.text(&ask, Rect::new(acts, row.y, ask_w, row.h), &TextStyle::footnote().color(palette::TEXT_DIM));
        let go = ui.pill(wid("notes.bin-move"), Rect::new(right - keep_w - PILL_GAP - move_w, by, move_w, ROW_BUTTON), "Move", Some(Icon::Trash), PillStyle::Primary(REC)).clicked;
        if ui.pill(wid("notes.bin-keep"), Rect::new(right - keep_w, by, keep_w, ROW_BUTTON), "Keep", None, PillStyle::Utility).clicked {
            st.ui.notes_page.deleting = None;
        }
        return go.then_some(NotesCmd::DeleteAt(i));
    }
    // Four round buttons under the pointer; the length otherwise.
    let acts_w = 4.0 * ROW_BUTTON + 3.0 * 2.0;
    let title = Rect::new(x, row.y, (right - if hovered { acts_w } else { MINS_W } - 8.0 - x).max(0.0), row.h);
    ui.c.clip(title);
    ui.c.text(&e.title, title, &title_st);
    ui.c.unclip();
    if !hovered {
        if let Some(mins) = e.mins {
            ui.c.text(&format!("{mins} min"), Rect::new(right - MINS_W, row.y, MINS_W, row.h), &TextStyle::footnote().tabular().right().color(palette::TEXT_FAINT));
        }
        return None;
    }
    let mut out = None;
    if ui.button(wid_n("notes.row", i as u64), Rect::new(inner.x, inner.y, (title.right() - inner.x).max(0.0), inner.h)).clicked {
        out = Some(NotesCmd::OpenAt(i));
    }
    let mut bx = right - acts_w;
    for (id, icon) in [("notes.row-copy", Icon::Copy), ("notes.row-folder", Icon::Folder), ("notes.row-rename", Icon::Pencil), ("notes.row-bin", Icon::Trash)] {
        if ui.icon_button(wid_n(id, i as u64), Rect::new(bx, by, ROW_BUTTON, ROW_BUTTON), icon, palette::TEXT_DIM, 15.0).clicked {
            match icon {
                Icon::Copy => out = Some(NotesCmd::CopyAt(i)),
                Icon::Folder => out = Some(NotesCmd::RevealAt(i)),
                Icon::Pencil => {
                    let p = &mut st.ui.notes_page;
                    (p.renaming, p.deleting) = (Some((i, e.title.chars().take(lib::MAX_TITLE).collect())), None);
                    ui.focus_text(wid("notes.rename"), e.title.chars().count().min(lib::MAX_TITLE));
                }
                _ => {
                    let p = &mut st.ui.notes_page;
                    (p.renaming, p.deleting) = (None, Some(i));
                }
            }
        }
        bx += ROW_BUTTON + 2.0;
    }
    out
}

fn draw_listening(ui: &mut Ui, st: &mut AppState, r: Rect) {
    let r = Rect::new(r.x, r.y + 4.0, r.w.min(420.0), r.h);
    // A question to Oyen, or his answer, takes the words' place until Back.
    if st.notes.ask != Ask::None {
        draw_asked(ui, st, r);
        ui.request_live();
        return;
    }
    let y = headline(ui, r, "Oyen is listening");
    let live = st.notes.live;
    let rows = [("You", "microphone", st.notes.mic_on, st.notes.mic), ("The call", OWN_SOUND, st.notes.pc_on, st.notes.pc)];
    let label = TextStyle::footnote().weight(Weight::Semibold);
    let meter = |ui: &mut Ui, bar: Rect, ry: f32, source: &str, on: bool, level: f32| {
        if on {
            ui.c.fill_rrect(bar, BAR_H / 2.0, palette::SURFACE);
            // A square-root scale, so quiet speech still moves the bar.
            let w = (bar.w * level.clamp(0.0, 1.0).sqrt()).max(BAR_H);
            ui.c.fill_rrect(Rect::new(bar.x, bar.y, w, bar.h), BAR_H / 2.0, ACCENT);
        } else {
            ui.c.text(&format!("No {source}"), Rect::new(bar.x, ry, bar.w, 16.0), &TextStyle::footnote().color(palette::TEXT_FAINT));
        }
    };
    let Some(state) = live else {
        let y = para(ui, Rect::new(r.x, y + 4.0, r.w, 40.0), "Stop when the meeting ends, and he'll write it up.", palette::TEXT_DIM) + 14.0;
        for (i, (name, source, on, level)) in rows.into_iter().enumerate() {
            let ry = y + i as f32 * METER_ROW;
            ui.c.text(name, Rect::new(r.x, ry, 70.0, 16.0), &label);
            meter(ui, Rect::new(r.x + 74.0, ry + 5.0, (r.w - 74.0).max(0.0), BAR_H), ry, source, on, level);
        }
        let says = "Let people know you're taking notes. To ask Oyen what you missed mid-meeting, turn on Live words before you start.";
        para(ui, Rect::new(r.x, y + 2.0 * METER_ROW + 4.0, r.w, 32.0), says, palette::TEXT_FAINT);
        // The bars follow the voices.
        ui.request_live();
        return;
    };
    // With live words the two bars share one line right under the headline:
    // the words and the line to ask on get the room.
    let ry = y + 8.0;
    let half = (r.w - 16.0) / 2.0;
    for (i, (name, source, on, level)) in rows.into_iter().enumerate() {
        let x = r.x + i as f32 * (half + 16.0);
        let name_w = if i == 0 { 30.0 } else { 54.0 };
        ui.c.text(name, Rect::new(x, ry, name_w, 16.0), &label);
        meter(ui, Rect::new(x + name_w + 4.0, ry + 5.0, (half - name_w - 4.0).max(0.0), BAR_H), ry, source, on, level);
    }
    let top = ry + METER_ROW_LIVE + 2.0;
    let bottom = r.y - 4.0 + HEIGHT - 6.0;
    // Oyen can be asked while the words come (not once they stopped for this meeting).
    let asking = !matches!(state, LiveState::Off(_));
    let words_bottom = if asking { bottom - ASK_H - 6.0 } else { bottom };
    draw_words(ui, st, Rect::new(r.x, top, r.w, (words_bottom - top).max(0.0)), state);
    if asking {
        draw_ask_line(ui, st, Rect::new(r.x, bottom - ASK_H, r.w, ASK_H));
    }
    // The bars follow the voices.
    ui.request_live();
}

/// Under the live words: a question to Oyen (Enter sends it), and Catch
/// me up for someone who fell behind.
fn draw_ask_line(ui: &mut Ui, st: &mut AppState, r: Rect) {
    let catch_w = ui.pill_width("Catch me up", false, true);
    let field = Rect::new(r.x, r.y, (r.w - catch_w - PILL_GAP).max(0.0), r.h);
    let typed = ui.text_input_row(wid("notes.ask"), field, &mut st.ui.notes_page.ask, "Ask Oyen about this meeting", MAX_QUESTION, ACCENT, Some(Icon::Message));
    if typed.submitted && !st.ui.notes_page.ask.trim().is_empty() {
        ui.blur();
        st.cmd(Command::Notes(NotesCmd::Ask));
    }
    if ui.pill(wid("notes.catch-up"), Rect::new(r.right() - catch_w, r.y, catch_w, PILL_SMALL), "Catch me up", None, PillStyle::Primary(ACCENT)).clicked {
        ui.blur();
        st.cmd(Command::Notes(NotesCmd::CatchUp));
    }
}

/// A question on its way, Oyen's answer, or why there is none. He keeps
/// listening beside it; Back shows the live words again.
fn draw_asked(ui: &mut Ui, st: &mut AppState, r: Rect) {
    let ask = st.notes.ask.clone();
    let question = ask.question().to_string();
    let buttons_y = r.y - 4.0 + HEIGHT - 6.0 - PILL_SMALL;
    let quoted = format!("\u{201c}{question}\u{201d}");
    let mut list: Vec<(&str, &str, Option<Icon>, PillStyle)> = Vec::new();
    let mut cmds = Vec::new();
    match &ask {
        Ask::None => return,
        Ask::Waiting { .. } => {
            let y = headline(ui, r, if question.is_empty() { "Oyen is catching you up\u{2026}" } else { "Oyen is looking it up\u{2026}" });
            let y = if question.is_empty() { y } else { para(ui, Rect::new(r.x, y + 4.0, r.w, 34.0), &quoted, palette::TEXT_DIM) };
            para(ui, Rect::new(r.x, y + 8.0, r.w, 40.0), "He reads back what was said so far, and keeps listening.", palette::TEXT_FAINT);
            list.push(("notes.ask-back", "Back to the words", None, PillStyle::Utility));
            cmds.push(NotesCmd::AskClose);
        }
        Ask::Answer { lines, at, .. } => {
            let title = if question.is_empty() { "Here's what you missed".to_string() } else { quoted };
            let upto = format!("up to {}", fmt_length(*at));
            let upto_w = ui.c.measure(&upto, &TextStyle::caption().tabular(), 200.0).0 + 2.0;
            let head = Rect::new(r.x, r.y, (r.w - upto_w - 10.0).max(0.0), 18.0);
            ui.c.clip(head);
            ui.c.text(&title, head, &TextStyle::footnote().weight(Weight::Semibold));
            ui.c.unclip();
            let copied = st.ui.notes_note.as_ref().filter(|(_, until)| ui.now < *until).map(|(t, _)| t.clone());
            ui.c.text(copied.as_deref().unwrap_or(&upto), Rect::new(r.right() - upto_w - 20.0, r.y, upto_w + 20.0, 18.0), &TextStyle::caption().tabular().right().color(if copied.is_some() { ACCENT } else { palette::TEXT_FAINT }));
            // His lines, with the wheel when they don't all fit.
            let view = Rect::new(r.x, r.y + 24.0, r.w, (buttons_y - 8.0 - (r.y + 24.0)).max(0.0));
            let body = TextStyle::footnote().wrap().top();
            let texts: Vec<(String, f32)> = lines.iter().map(|l| (l.clone(), ui.c.measure(l, &body, view.w - 14.0).1)).collect();
            let total: f32 = texts.iter().map(|(_, h)| h + 4.0).sum();
            let max_scroll = (total - view.h).max(0.0);
            let notches = ui.wheel_in(view);
            let p = &mut st.ui.notes_page;
            p.answer_scroll = (p.answer_scroll - notches * 30.0).clamp(0.0, max_scroll);
            let mut y = view.y - p.answer_scroll;
            ui.c.clip(view);
            for (text, h) in &texts {
                ui.c.fill_circle(Point::new(r.x + 4.0, y + 8.0), 2.0, ACCENT);
                ui.c.text(text, Rect::new(r.x + 14.0, y, view.w - 14.0, h + 1.0), &body);
                y += h + 4.0;
            }
            ui.c.unclip();
            if max_scroll > 0.0 {
                let h = (view.h * view.h / total).max(14.0);
                ui.c.fill_rrect(Rect::new(view.right() - 3.0, view.y + (view.h - h) * p.answer_scroll / max_scroll, 3.0, h), 1.5, Color::white(0.16));
            }
            list.push(("notes.ask-back", "Back to the words", None, PillStyle::Primary(ACCENT)));
            list.push(("notes.ask-copy", "Copy", Some(Icon::Copy), PillStyle::Neutral));
            cmds.extend([NotesCmd::AskClose, NotesCmd::AskCopy]);
        }
        Ask::Failed { why, .. } => {
            let y = headline(ui, r, "No answer this time");
            para(ui, Rect::new(r.x, y + 4.0, r.w, 60.0), why.line(), palette::TEXT_DIM);
            if *why != poni_core::notes_ask::Problem::NotOffered {
                list.push(("notes.ask-again", "Ask again", None, PillStyle::Primary(ACCENT)));
                cmds.push(if question.is_empty() { NotesCmd::CatchUp } else { NotesCmd::Ask });
            }
            list.push(("notes.ask-back", "Back to the words", None, PillStyle::Utility));
            cmds.push(NotesCmd::AskClose);
        }
    }
    for (clicked, cmd) in buttons(ui, r.x, buttons_y, &list).into_iter().zip(cmds) {
        if clicked {
            // Ask again sends the same words.
            if cmd == NotesCmd::Ask {
                st.ui.notes_page.ask = question.clone();
            }
            if cmd == NotesCmd::AskClose {
                st.ui.notes_page.answer_scroll = 0.0;
            }
            st.cmd(Command::Notes(cmd));
        }
    }
}

/// The live words in `r`: the last turns, the newest line at the bottom
/// once they fill it, the words that may still change in grey. Until the
/// first word, and when the line is down or live words are off for this
/// meeting, a line saying so.
fn draw_words(ui: &mut Ui, st: &AppState, r: Rect, state: LiveState) {
    let w = &st.notes.words;
    let said = w.turns.join("\n");
    // Asked for with this meeting, and not refused by the server.
    let translating = !w.untranslated && (!w.tr.is_empty() || st.settings.notes_translation().is_some());
    let note = match state {
        LiveState::Connecting | LiveState::On if w.untranslated => Some("Live translation isn't available right now. The words show as they are said."),
        LiveState::Connecting | LiveState::On if said.is_empty() && w.grey.is_empty() && translating => Some("Words will show here as people talk, Chinese with its English under it\u{2026}"),
        LiveState::Connecting | LiveState::On if said.is_empty() && w.grey.is_empty() => Some("Words will show here as people talk\u{2026}"),
        LiveState::Connecting | LiveState::On => None,
        LiveState::Again => Some("Reconnecting\u{2026} The recording goes on."),
        LiveState::Off(LiveOff::NotOffered) => Some("Live words aren't available right now. Oyen writes the notes after Stop, as before."),
        LiveState::Off(LiveOff::Cap) => Some("This month's live minutes are used up. Oyen writes the notes after Stop, as before."),
        LiveState::Off(LiveOff::NotAllowed) => Some("Live words aren't on this account. Oyen writes the notes after Stop, as before."),
        LiveState::Off(LiveOff::GaveUp) => Some("Live words stopped. The recording goes on, and Oyen writes the notes after Stop."),
    };
    let mut r = r;
    if let Some(note) = note {
        let style = TextStyle::caption().color(palette::TEXT_FAINT).wrap().top();
        let (_, h) = ui.c.measure(note, &style, r.w);
        // Under the words when there are some; where they would start when not.
        let y = if said.is_empty() { r.y + 2.0 } else { r.bottom() - h };
        ui.c.text(note, Rect::new(r.x, y, r.w, h + 1.0), &style);
        r.h = (r.h - h - 4.0).max(0.0);
        if said.is_empty() && w.grey.is_empty() {
            return;
        }
    }
    if !w.tr.is_empty() {
        return draw_pairs(ui, w, r);
    }
    let all = match (said.is_empty(), w.grey.is_empty()) {
        (_, true) => said.clone(),
        (true, false) => w.grey.clone(),
        (false, false) => format!("{said} {}", w.grey),
    };
    let style = TextStyle::footnote().wrap().top();
    let (_, h) = ui.c.measure(&all, &style, r.w);
    // From the top while they fit; then the newest stay in sight.
    let y = if h <= r.h { r.y } else { r.bottom() - h };
    ui.c.clip(r);
    // Everything in grey, then the final words over it in white: the same
    // lines, since the final words are the start of the same text.
    ui.c.text(&all, Rect::new(r.x, y, r.w, h + 1.0), &style.color(palette::TEXT_FAINT));
    if !said.is_empty() {
        ui.c.text(&said, Rect::new(r.x, y, r.w, h + 1.0), &style.color(palette::TEXT));
    }
    ui.c.unclip();
}

/// A translated meeting's turns in `r`: what was said, small and dim, over
/// its translation, the line to read. A turn that needs none (said in the
/// language read already) is that line itself. The words that may still
/// change go on in grey where the speaking is. Once the turns fill the room
/// the oldest leave whole, so no line is ever cut in half.
fn draw_pairs(ui: &mut Ui, w: &Shown, r: Rect) {
    let said = TextStyle::caption().wrap().top();
    let read = TextStyle::footnote().wrap().top();
    // What was said, how much of it is final, and its translation.
    let mut turns: Vec<(String, usize, &str)> = w.turns.iter().zip(&w.tr).map(|(t, tr)| (t.clone(), t.len(), tr.as_str())).collect();
    if !w.grey.is_empty() {
        match turns.last_mut() {
            // The same sentence going on: on its line (a space only between words written with them).
            Some((text, ..)) if !ends_sentence(text) => {
                if text.ends_with(|c: char| c.is_ascii()) && w.grey.starts_with(|c: char| c.is_ascii()) {
                    text.push(' ');
                }
                text.push_str(&w.grey);
            }
            _ => turns.push((w.grey.clone(), 0, "")),
        }
    }
    // A turn with no translation: one still to come (Chinese: it waits dim, and doesn't turn white for a moment
    // first), or one that needs none.
    let waits = |text: &str| text.chars().any(|c| c >= '\u{2e80}');
    // Newest first, and only the turns that fit whole: a line cut in half at
    // the top reads as a fault, and nothing above the room is measured or drawn.
    let mut fit: Vec<(usize, f32, f32)> = Vec::new();
    let mut used = 0.0;
    for (i, (text, _, tr)) in turns.iter().enumerate().rev() {
        let own = tr.is_empty() && !waits(text);
        let top = ui.c.measure(text, if own { &read } else { &said }, r.w).1;
        let under = if tr.is_empty() { 0.0 } else { ui.c.measure(tr, &read, r.w).1 };
        let h = top + under + if fit.is_empty() { 0.0 } else { PAIR_GAP };
        if used + h > r.h && !fit.is_empty() {
            break;
        }
        used += h;
        fit.push((i, top, under));
    }
    // From the top; one turn longer than the room keeps its end in sight.
    let mut y = if used <= r.h { r.y } else { r.bottom() - used };
    ui.c.clip(r);
    for &(i, top, under) in fit.iter().rev() {
        let (text, fin, tr) = &turns[i];
        let own = tr.is_empty() && !waits(text);
        let style = if own { &read } else { &said };
        let at = Rect::new(r.x, y, r.w, top + 1.0);
        // The words that may still change in grey, then the final ones over
        // them: the same lines, since the final words are the start of the
        // same text. A turn that is all final is drawn once.
        if *fin < text.len() {
            ui.c.text(text, at, &style.color(palette::TEXT_FAINT));
        }
        if *fin > 0 {
            let colour = match (own, *fin < text.len()) {
                (true, _) => palette::TEXT,
                (false, false) => palette::TEXT_DIM,
                // Over the grey, as much of its own as makes the two together a finished line's dim: the sentence
                // doesn't change shade when its last word turns final.
                (false, true) => Color::white(1.0 - (1.0 - palette::TEXT_DIM.a) / (1.0 - palette::TEXT_FAINT.a)),
            };
            ui.c.text(&text[..*fin], at, &style.color(colour));
        }
        if !tr.is_empty() {
            ui.c.text(tr, Rect::new(r.x, y + top, r.w, under + 1.0), &read.color(palette::TEXT));
        }
        y += top + under + PAIR_GAP;
    }
    ui.c.unclip();
}

fn draw_sending(ui: &mut Ui, r: Rect, sent: u32, parts: u32, all: f32) {
    let r = Rect::new(r.x, r.y + 4.0, r.w.min(420.0), r.h);
    let y = headline(ui, Rect::new(r.x, r.y, r.w - all, r.h), "Sending the meeting to Oyen");
    let line = if parts > 1 { format!("Part {} of {parts}", (sent + 1).min(parts)) } else { "One part".to_string() };
    let y = para(ui, Rect::new(r.x, y + 4.0, r.w - all, 20.0), &line, palette::TEXT_DIM) + 12.0;
    let bar = Rect::new(r.x, y, r.w, BAR_H);
    ui.c.fill_rrect(bar, BAR_H / 2.0, palette::SURFACE);
    let done = if parts == 0 { 0.0 } else { sent as f32 / parts as f32 };
    ui.c.fill_rrect(Rect::new(bar.x, bar.y, (bar.w * done).max(BAR_H), bar.h), BAR_H / 2.0, ACCENT);
    para(ui, Rect::new(r.x, y + 20.0, r.w, 40.0), "You can close the island: the notes come by themselves.", palette::TEXT_FAINT);
}

fn draw_writing(ui: &mut Ui, st: &AppState, r: Rect, since: f64, all: f32) {
    let r = Rect::new(r.x, r.y + 4.0, r.w.min(420.0), r.h);
    let y = headline(ui, Rect::new(r.x, r.y, r.w - all, r.h), "Oyen is writing your notes\u{2026}");
    // About a minute for each 20 minutes of meeting, as the server takes it.
    let mins = (st.notes.secs / 1200.0).ceil().max(1.0) as u32;
    let line = format!("{} so far \u{b7} usually about {mins} min for a meeting this long", fmt_length(st.now - since));
    let y = para(ui, Rect::new(r.x, y + 4.0, r.w - all, 36.0), &line, palette::TEXT_DIM);
    para(ui, Rect::new(r.x, y + 12.0, r.w, 40.0), "You can close the island: the notes come by themselves.", palette::TEXT_FAINT);
}

fn draw_ready(ui: &mut Ui, st: &mut AppState, r: Rect, all: f32) {
    // Only what the page shows: a meeting's transcript can run to thousands of lines.
    let Some((title, secs, s, actions, summary)) = st.notes.last.as_ref().map(|l| (l.notes.title.clone(), l.notes.secs, l.started, l.notes.actions.len(), l.notes.summary.iter().take(6).cloned().collect::<Vec<_>>())) else {
        return;
    };
    let r = Rect::new(r.x, r.y + 2.0, r.w.min(440.0), r.h);
    // The title and the line under it stop short of All notes (the column's corner, 420 wide at most).
    let short = (r.w.min(420.0) - all).max(0.0);
    let title_st = TextStyle::headline();
    ui.c.text(&title, Rect::new(r.x, r.y, short, 20.0), &title_st);
    let when = format!("{:02}:{:02} \u{b7} {} min \u{b7} {actions} action item{}", s.hour, s.minute, (secs as f32 / 60.0).round().max(1.0), if actions == 1 { "" } else { "s" });
    ui.c.text(&when, Rect::new(r.x, r.y + 22.0, short, 15.0), &TextStyle::caption().color(palette::TEXT_DIM));
    // The summary's first lines, as many as fit above the buttons.
    let buttons_y = r.bottom() - PILL_SMALL - 6.0;
    let mut y = r.y + 44.0;
    let body = TextStyle::footnote().wrap().top();
    ui.c.clip(Rect::new(r.x, y, r.w, buttons_y - 8.0 - y));
    for line in &summary {
        let text = format!("\u{2022}  {line}");
        let (_, h) = ui.c.measure(&text, &body, r.w);
        if y + h > buttons_y - 8.0 {
            break;
        }
        ui.c.text(&text, Rect::new(r.x, y, r.w, h + 1.0), &body);
        y += h + 3.0;
    }
    ui.c.unclip();
    if st.ui.notes_page.binning {
        // The bin asks once, where the buttons were: the file can be put back from there.
        let ask = format!("Move these notes to the {BIN}?");
        let ask_w = ui.c.measure(&ask, &TextStyle::footnote(), 300.0).0 + 2.0;
        ui.c.text(&ask, Rect::new(r.x, buttons_y, ask_w, PILL_SMALL), &TextStyle::footnote().color(palette::TEXT_DIM));
        let clicks = buttons(ui, r.x + ask_w + 10.0, buttons_y, &[("notes.bin-move", "Move", Some(Icon::Trash), PillStyle::Primary(REC)), ("notes.bin-keep", "Keep", None, PillStyle::Utility)]);
        if clicks[0] {
            st.cmd(Command::Notes(NotesCmd::DeleteLast));
        } else if clicks[1] {
            st.ui.notes_page.binning = false;
        }
    } else {
        let clicks = buttons(
            ui,
            r.x,
            buttons_y,
            &[
                ("notes.open", "Open notes", Some(Icon::Open), PillStyle::Primary(ACCENT)),
                ("notes.copy", "Copy", Some(Icon::Copy), PillStyle::Neutral),
                ("notes.folder", "", Some(Icon::Folder), PillStyle::Utility),
                ("notes.bin", "", Some(Icon::Trash), PillStyle::Utility),
                ("notes.done", "Done", None, PillStyle::Utility),
            ],
        );
        for (clicked, cmd) in clicks.into_iter().zip([Some(NotesCmd::Open), Some(NotesCmd::Copy), Some(NotesCmd::Folder), None, Some(NotesCmd::Done)]) {
            match cmd {
                Some(cmd) if clicked => st.cmd(Command::Notes(cmd)),
                None if clicked => st.ui.notes_page.binning = true,
                _ => {}
            }
        }
    }
    // "Copied", or that the bin didn't take the file: beside the line under the title.
    if let Some((text, until)) = st.ui.notes_note.clone() {
        if ui.now < until {
            let w = ui.c.measure(&text, &TextStyle::caption(), 200.0).0 + 2.0;
            ui.c.text(&text, Rect::new(r.x + short - w, r.y + 22.0, w, 15.0), &TextStyle::caption().color(ACCENT));
        }
    }
}

fn draw_failed(ui: &mut Ui, st: &mut AppState, r: Rect, p: Problem, all: f32) {
    let r = Rect::new(r.x, r.y + 18.0, r.w.min(420.0), r.h);
    let y = headline(ui, Rect::new(r.x, r.y, r.w - all, r.h), p.title());
    let y = para(ui, Rect::new(r.x, y + 4.0, r.w, 60.0), &p.line(), palette::TEXT_DIM) + 14.0;
    let mut list: Vec<(&str, &str, Option<Icon>, PillStyle)> = Vec::new();
    let mut cmds = Vec::new();
    if p == Problem::Capture(CaptureIssue::MicDenied) {
        list.push(("notes.mic-settings", "Open microphone settings", Some(Icon::Open), PillStyle::Primary(ACCENT)));
        cmds.push(Command::OpenUrl(MIC_SETTINGS.into()));
    }
    let kept = st.ui.notes_kept;
    if kept && p.retryable() {
        let label = if p == Problem::Unfinished { "Write it up" } else { "Try again" };
        list.push(("notes.retry", label, None, PillStyle::Primary(ACCENT)));
        cmds.push(Command::Notes(NotesCmd::Retry));
    }
    // No Studio Pro: where a voucher is used (then Try again, with the recording kept).
    if p == Problem::ProRequired {
        list.push(("notes.voucher", super::addons::VOUCHER, Some(Icon::Open), PillStyle::Neutral));
        cmds.push(Command::OpenAccount);
    }
    if kept {
        list.push(("notes.discard", "Throw away", Some(Icon::Trash), PillStyle::Utility));
        cmds.push(Command::Notes(NotesCmd::Discard));
    } else {
        list.push(("notes.done", "OK", None, PillStyle::Utility));
        cmds.push(Command::Notes(NotesCmd::Done));
    }
    for (clicked, cmd) in buttons(ui, r.x, y, &list).into_iter().zip(cmds) {
        if clicked {
            st.cmd(cmd);
        }
    }
}

// ---------------------------------------------------------------- the pictures

/// A made-up list of saved notes for the self-test's and the Mac's
/// pictures: eight meetings up to `today`, no real names, nothing on disk.
pub fn picture_library(today: &LocalDateTime) -> Vec<Entry> {
    let rows: [(i64, u8, u8, &str, u32); 8] = [
        (0, 14, 5, "Studio launch plan", 31),
        (0, 10, 30, "Weekly sync: pricing page", 24),
        (1, 16, 0, "Design review, onboarding", 47),
        (2, 9, 15, "Rapat anggaran kuartal satu", 58),
        (5, 13, 0, "Vendor call: render machines", 19),
        (8, 11, 45, "Roadmap planning", 72),
        (12, 15, 20, "Wawancara kandidat desainer", 36),
        (19, 10, 0, "Kickoff: meeting notes", 42),
    ];
    rows.iter()
        .map(|&(ago, hour, minute, title, mins)| {
            let d = today.add_days(-ago);
            let started = LocalDateTime { hour, minute, second: 0, ..d };
            let name = poni_core::notes::file_name(&started, title);
            Entry { file: name.clone(), name, started, title: title.to_string(), mins: Some(mins) }
        })
        .collect()
}

/// A made-up conference talk heard with Live translation, for the same
/// pictures: two Chinese sentences over their English, a question from
/// the floor in English (it needs no translation), and an answer still
/// being said. Speaker labels, no names.
pub fn picture_translated() -> Shown {
    Shown {
        turns: vec![
            "Speaker 1: \u{5927}\u{5bb6}\u{597d}\u{ff0c}\u{6b22}\u{8fce}\u{53c2}\u{52a0}\u{4eca}\u{5929}\u{7684}\u{5927}\u{4f1a}\u{3002}".into(),
            "\u{4eca}\u{5e74}\u{6211}\u{4eec}\u{7684}\u{91cd}\u{70b9}\u{662f}\u{628a}\u{6a21}\u{578b}\u{505a}\u{5f97}\u{66f4}\u{5c0f}\u{3001}\u{66f4}\u{5feb}\u{3002}".into(),
            "Speaker 2: Thanks. Could you share the slides after the talk?".into(),
            "Speaker 1: \u{5f53}\u{7136}\u{53ef}\u{4ee5}\u{ff0c}".into(),
        ],
        tr: vec![
            "Hello everyone, welcome to today's conference.".into(),
            "This year our focus is on making the models smaller and faster.".into(),
            String::new(),
            "Of course,".into(),
        ],
        grey: "\u{4f1a}\u{540e}\u{6211}\u{4eec}\u{4f1a}\u{53d1}\u{7ed9}\u{5927}\u{5bb6}".into(),
        untranslated: false,
    }
}

/// A made-up catch-up, for the same pictures: what Oyen answers three
/// minutes into the launch meeting of the live words' picture.
pub fn picture_answer() -> Ask {
    Ask::Answer {
        question: String::new(),
        lines: vec![
            "Now: the pricing page, and what still needs checking before it goes up.".into(),
            "Rilisnya hari Jumat; undangannya sudah dikirim [0:48].".into(),
            "The deck goes to the team by Thursday [1:32].".into(),
        ],
        at: 187.0,
    }
}
