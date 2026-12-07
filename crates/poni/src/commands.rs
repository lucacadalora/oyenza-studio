//! Side effects requested by pages; executed by the app after each frame.

use crate::pages::PageKind;
use studio_usage::ProviderId;

#[derive(Clone, Debug, PartialEq)]
pub enum MediaCmd {
    PlayPause,
    Next,
    Prev,
    /// Seek to absolute position in seconds.
    Seek(f64),
    /// The pointer reached the progress bar or the back button: get ready
    /// (Apple Music's own controls are looked up before the press, not during it).
    Prepare,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sound {
    /// Gentle chime (timer finished, reminder).
    Chime,
    /// Short tick (button feedback) — currently unused.
    Tick,
}

/// Phone drop (the Shelf's phone panel).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhoneCmd {
    /// Start it (or try again after an error).
    Open,
    /// Stop it; files still coming in are dropped.
    Close,
    /// Answer the phone's question.
    Answer { id: u64, accept: bool },
}

/// Paired phones (also in the Shelf's phone panel; `services::pairdrop`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PairCmd {
    /// Show a pairing QR code in the panel.
    Begin,
    /// Back to the same-Wi-Fi code (a pairing code stops working).
    Back,
    /// Show the paired phones.
    List,
    /// Forget a paired phone (by its room on the meeting server).
    Remove(String),
}

/// Requests for the Oyenza worker (`services::oyenza`).
#[derive(Clone, Debug, PartialEq)]
pub enum OyenzaCmd {
    /// Ask for a sign-in code to show.
    SignIn,
    /// Stop waiting for the code's approval.
    Cancel,
    /// Sign this PC out (and tell the server).
    Disconnect,
    /// Save a spend typed in the island.
    Note(String),
    /// Take back a spend just saved (its id).
    Undo(String),
    /// The Oyenza tab opened: today's money and the bills, now.
    Refresh,
    /// The Health tab opened: the steps from the phone, now (unless just asked for).
    RefreshHealth,
    /// Today's Try again: the day, now (unless just asked for).
    RefreshDay,
    /// A Pro add-on's page, or Add-ons, opened: whether the account has
    /// Studio Pro, now (unless just asked).
    CheckPro,
    /// The account's page was opened from here: for a while the next looks
    /// at Pro come closer together (`oyenza::PRO_BACK_GAP_S`), so Pro shows
    /// soon after a voucher was used there.
    AccountOpened,
}

/// Requests for Notifications (`services::notifications`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotifyCmd {
    /// Ask Windows to let the island read notifications (its question).
    Ask,
    /// Look again at what Windows allows: the page opened, and the person
    /// may have changed it in Windows' settings meanwhile.
    Check,
    /// Open Windows' settings for which apps may read notifications.
    OpenWindowsSettings,
}

/// What the AI tab asks for. Hide and Show change `settings.usage`; the rest
/// go to its worker (`services::usage`).
#[derive(Clone, PartialEq)]
pub enum UsageCmd {
    /// Read every service now.
    Refresh,
    /// Keep a key typed for a service, sealed (DPAPI / the keychain), under
    /// its secret name (`usage::KeyAsk::secret`).
    SetKey { secret: &'static str, key: String },
    /// Forget a typed key.
    ClearKey(&'static str),
    /// Connect inference.oyenza.com: ask for a code to show.
    Connect,
    /// Stop waiting for the code's approval.
    CancelConnect,
    /// Disconnect inference.oyenza.com (its key stops working there too).
    Disconnect,
    /// Start a service's own sign-in on this computer (Claude Code's
    /// `claude auth login`, or the Claude app): `studio_usage::claude::sign_in`.
    SignIn(ProviderId),
    /// Take a service's card off the tab.
    Hide(ProviderId),
    /// Put it back, even when nothing of it is on this computer (a service
    /// that takes a typed key).
    Show(ProviderId),
}

/// Never shows a typed key (a command may end up in the log).
impl std::fmt::Debug for UsageCmd {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UsageCmd::Refresh => f.write_str("Refresh"),
            UsageCmd::SetKey { secret, .. } => write!(f, "SetKey({secret})"),
            UsageCmd::ClearKey(secret) => write!(f, "ClearKey({secret})"),
            UsageCmd::Connect => f.write_str("Connect"),
            UsageCmd::CancelConnect => f.write_str("CancelConnect"),
            UsageCmd::Disconnect => f.write_str("Disconnect"),
            UsageCmd::SignIn(id) => write!(f, "SignIn({})", id.key()),
            UsageCmd::Hide(id) => write!(f, "Hide({})", id.key()),
            UsageCmd::Show(id) => write!(f, "Show({})", id.key()),
        }
    }
}

/// The IELTS page's buttons; `poni_core::ielts::Coach` decides what each
/// does in the moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IeltsCmd {
    /// Mulai (and Lagi on the result): a session at the picked level.
    Start,
    /// The mic button: answer now, or stop the answer.
    Mic,
    /// Lewati: the next question, this one unscored.
    Skip,
    /// Udahan or Selesai: end the session.
    Quit,
    /// Coba lagi.
    Retry,
}

/// The Notes page's buttons (the Meeting notes add-on).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotesCmd {
    /// Take notes: Oyen starts listening.
    Start,
    /// Stop: the meeting is over, its notes get written.
    Stop,
    /// Try again: hand the kept recording over again.
    Retry,
    /// Throw the kept recording away.
    Discard,
    /// Open the notes' file, or the notes folder.
    Open,
    Folder,
    /// Copy the notes (without the transcript) as Markdown.
    Copy,
    /// Back to Take notes.
    Done,
    /// How the next meeting is heard: notes after Stop, Live words (the
    /// words on the page while people talk) or Live translation (each
    /// Chinese sentence in English too). With either of the last two the
    /// meeting's sound goes to Jatevo AI's audio API during it.
    Mode(poni_core::settings::NotesMode),
    /// Ask Oyen about the meeting so far, while he listens with live words:
    /// what is typed on the page (`NotesUi::ask`; nothing typed: catch me up).
    Ask,
    /// Catch me up, whatever is typed.
    CatchUp,
    /// Back to the live words, and the answer onto the clipboard.
    AskClose,
    AskCopy,
    /// The notes saved so far, as a list: open it (the folder is read) or close it.
    Library(bool),
    /// A row of that list, by its place in `NotesUi::list`: open its file,
    /// copy its notes, show it in its folder, give it the title typed
    /// (`NotesUi::renaming`), or move it to the bin.
    OpenAt(u16),
    CopyAt(u16),
    RevealAt(u16),
    RenameAt(u16),
    DeleteAt(u16),
    /// The notes just saved go to the bin (the page asked first), and the
    /// page goes back to Take notes.
    DeleteLast,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Media(MediaCmd),
    /// Open a file/folder with its default handler.
    OpenPath(String),
    /// Show a file in Explorer.
    RevealPath(String),
    /// Begin an OLE drag of these paths out of the island.
    DragOut(Vec<String>),
    /// Request a thumbnail for a shelf item (async; arrives as `AppEvent::ShelfThumb`).
    LoadThumb(String),
    /// Give the island keyboard focus for a text field.
    FocusText,
    /// The Script page's Paste: the clipboard's text, line breaks kept,
    /// becomes the script.
    ScriptPaste,
    /// The Script page's Record: Oyenza Studio Recorder records the screen
    /// the island is on (`services::recorder`).
    RecordScreen,
    /// The Record page's Record: a recording of `settings.record`'s target
    /// with its camera, microphone and system sound (`services::recorder`).
    Record,
    /// Pause, resume or stop the recording under way (the Record page).
    RecordPause,
    RecordResume,
    RecordStop,
    /// Drop keyboard focus.
    BlurText,
    /// Persist `AppState::store` soon.
    SaveStore,
    /// Persist `AppState::settings` now (after a page toggled a setting).
    SaveSettings,
    /// Open the Settings window, or bring it forward (the gear, Windows).
    OpenSettings,
    SetPage(PageKind),
    /// Keep the island open even when the cursor leaves.
    SetPinned(bool),
    Collapse,
    Play(Sound),
    /// Open a URL in the default browser.
    OpenUrl(String),
    /// Open the account's page in the browser (`oyenza::ACCOUNT_PAGE`: its
    /// plans, and where a voucher is used), and ask about Pro again as the
    /// person comes back.
    OpenAccount,
    /// Update to the version the update file offers: install it (Windows,
    /// once its Setup is downloaded), or its release page or DMG.
    Update,
    /// Install it the next time the app starts (Windows).
    InstallOnNextStart,
    /// Settings' Check now: read the update file now, as the menu's Check
    /// for updates… does (`AppState::update.said` takes the answer).
    CheckForUpdates,
    /// Start/stop the 1 Hz system-stats sampler.
    WantStats(bool),
    /// Start with Windows on or off (the Settings page's switch).
    SetAutostart(bool),
    /// Open the System page on this module (a Today ring was clicked).
    OpenSystem(poni_core::sysmon::Module),
    /// Request an app's icon for the System page (arrives in `AppState::app_icons`).
    LoadAppIcon(String),
    /// Show over games: find out whether Windows lets Poni read frames
    /// (the answer lands in `AppState::game.access`).
    CheckFps,
    /// Show over games: ask Windows once for the right to read frames.
    AllowFps,
    Phone(PhoneCmd),
    Pair(PairCmd),
    Oyenza(OyenzaCmd),
    Ielts(IeltsCmd),
    Notes(NotesCmd),
    /// Get one of Prayer times' online city files ("ed", "near/55_-5"; the
    /// answer: `AppEvent::Cities`).
    GetCities(String),
    /// Notifications.
    Notify(NotifyCmd),
    Usage(UsageCmd),
    /// The Downloads page (`pages::downloads`).
    Download(DownloadCmd),
}

/// What the Downloads page asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum DownloadCmd {
    /// Download `url`'s video or sound.
    Start { url: String, mode: poni_core::ytdlp::Mode },
    /// Stop a download; one still waiting its turn leaves the list (Cancel).
    Stop(u64),
    /// Take a finished, failed or stopped job off the list.
    Remove(u64),
    ClearDone,
    /// Open the finished file, or show it in its folder.
    Open(u64),
    Reveal(u64),
    /// Put the clipboard's link in the page's link field.
    PasteLink,
}
