# Oyenza Studio architecture

Oyenza Studio is a "living notch" for Windows 10/11: a black island that hangs from the
top-centre of the screen, shows live activities (media, timers, pop-ups) while
collapsed, and expands on hover into pages (Music + synced lyrics, Today,
Shelf, Tasks, Focus, AI and Oyenza, plus the add-ons' Health, IELTS, Notes,
System, Script, Prayer, Stocks, Caffeine and Downloads pages once they are switched on). The Shelf's Phone drop serves a
small web page on the local network so a phone can send files to it.

It was called Oyen Poni until 0.2.0, and plain Poni before that. The code keeps the
old short name where people don't see it: the crates (`poni`, `poni-core`), `poni.exe`,
its folders (`%LOCALAPPDATA%\Programs\Poni`, `%APPDATA%\Poni`), the uninstall key and
Run value, `Local\Poni.Island`, the Mac bundle id `com.oyenza.poni` and the `PONI_*`
variables. Changing those would break upgrades and settings, so they stay. New
crates take the new name (`studio-usage`, `studio-diorama`).

## Crates

| Crate | What | Builds on |
|---|---|---|
| `crates/poni-core` | Pure logic + models: geometry/colour, springs, LRC parsing, LRCLIB URL/JSON, Apple Music lyrics (web-player token, API replies, TTML), romaji under Japanese, Korean and Chinese lyrics (`romanize/`; Japanese kanji come from Windows' reading analyzer, or from Oyenza Studio's own dictionary, `romanize/ja_dict.rs` with `data/ja-readings.dic.zst`, built by `tools/make_ja_dict.py`, which both apps download as the Japanese readings add-on), player metadata fix-ups, Pomodoro, the steps snapshot Oyenza sends (`health.rs`), tasks, shelf, settings, JSON store, SVG path parser, Oyen's face (`oyen/`, a port of the Oyenza app's built face, checked against its Swift port by `oyen/swift_check.rs`), Phone drop (`phonedrop/`: the LAN web server, the phone page, safe file names, QR codes), add-ons (`addons.rs`: each add-on's files with their size and SHA-256, and what the Add-ons page says; `sha256.rs` checks them), prayer times (`prayer/`: Adhan's sun math ported from adhan-js, with Kemenag RI's rules for Indonesia, Umm al-Qura for Saudi Arabia and each country's method elsewhere, checked against Kemenag's published 2026 schedule, Oyen Umroh's engine and adhan-js itself; Kemenag's places are `addons/sholat/places.json`; the world's cities are small files on the website, `site/places/1/`, built by `tools/make_world_places.py` and read by `prayer/world.rs`), the Caffeine add-on's numbers (`caffeine.rs`: the drinks by shots and beans or by serving, the curve of the caffeine still in the body, last call and the reminder's time, every number's source in docs/caffeine.md), the System page's arithmetic (`sysmon.rs`: CPU load, per-app usage from two process lists, the process list's binary layout, a minute of history, number formats), the whole PC's power (`power.rs`: the Corsair HXi/RMi and MSI Ai power supplies' USB protocols, decoded from their replies, and the estimate when a PSU doesn't report). **No OS calls** beyond `std` file and socket I/O (`store`, `phonedrop`), so the server's tests run over real sockets anywhere. | any OS (`cargo test -p poni-core`) |
| `crates/studio-usage` | The AI tab's readers: one per AI coding service behind one contract, heads-up notices from their readings, and inference.oyenza.com's device connect; see [AI usage](#ai-usage). Pure, like poni-core, and built for size. | any OS (`cargo test -p studio-usage`) |
| `crates/studio-diorama` | The Diorama theme's picture: the resting pill as a small window onto a pixel-art place that keeps the day's hours (a house, a tree, a sky that follows the clock, and a glass ball that rolls from the house to the tree as night falls). `render` turns a `Moment` (the minute, when the sun rises and sets, where the ball is, what the clock says) into the pill's pixels for a `View` (its size and the display's scale); `width` and `H` are the pill's size (`LONG` by 38, about a notch). `Moment::slid` is the place with the ball slid by hand: the time runs on with the ball through the next sunset or sunrise. No clock, no state and no OS calls: the app says what time it is and draws the result as an image (`pill/diorama.rs`), so Windows and the Mac show the same pixels. Pure, with no dependencies, and built for size: it paints once a minute while the pill rests and for the frames of the ball's roll, never in a frame of anything else. | any OS (`cargo test -p studio-diorama`) |
| `crates/poni` | The Windows app (Win32 + Direct2D + WinRT via `windows` 0.58) | Windows only (`cargo wcheck` / `cargo wbuild` cross from macOS/Linux) |
| `crates/poni/src/mac/` | The Mac app (AppKit + Core Graphics + Core Text via `objc2`): its own window, renderer, main loop, notch layouts and menu bar item around the same state, pages, activities and Oyen. See [The Mac app](#the-mac-app). | macOS 14+ (`cargo mcheck` type-checks it from Linux) |

## Threads and data flow

```
 services (own threads / COM callbacks)          UI thread (owns everything below)
 ─────────────────────────────────────          ─────────────────────────────────
 media (GSMTC)      ─┐                           App ── AppState (state.rs)
 lyrics (LRCLIB)    ─┤  EventSink.send(AppEvent)  │      ├─ pages/*      draw via Ui, push Commands
 audio (volume)     ─┼──► mpsc + PostMessage ───► │      ├─ activities  collapsed pill content
 bluetooth          ─┤     (WM_APP_EVENT)         │      └─ island       spring-animated outline
 imaging (thumbs)   ─┤                            │
 phone drop (LAN)   ─┘ on demand, while the Shelf's phone panel is open
 frame clock thread ── WM_APP_FRAME (display vblank, only while animating)
```

* **Rendering**: `gfx.rs`. The island window is a fixed-size, per-pixel-alpha
  layered window big enough for the largest island (widest, tallest page plus
  spring overshoot); the island is drawn centred in it, so a morph never moves
  or resizes the window and the centre stays on one pixel. Dragged along the
  top edge (`Settings::island_x`, `poni_core::spot`), the window follows the
  island until it meets the monitor's edge, and from there the island moves
  inside the window, kept in by its outline's width as it morphs, so it opens
  away from the edge (`App::place_surface`, `App::place_island`).
  * GPU renderer (default): Direct2D on a Direct3D 11 device (hardware, else
    WARP) draws into a premultiplied flip-model swap chain that
    DirectComposition shows on the window. The layered window's own bitmap is
    then an invisible hit mask (alpha 1/255 where the island takes the mouse,
    0 elsewhere), refreshed at ~30 Hz while the island moves and exactly at
    rest, so transparent pixels stay click-through.
  * Software renderer (fallback: no DirectComposition, e.g. Wine; repeated
    device loss; `PONI_RENDERER=software`): Direct2D in software into a DIB
    pushed with `UpdateLayeredWindowIndirect`, copying only the rectangle the
    island covered this frame and last.
  * Content that fades in or out during a morph is drawn into an offscreen
    layer and composited (`Canvas::layered`): group opacity, and its text is
    rasterised once instead of re-hinting while it scales.
  * All coordinates are **DIPs** (the render target DPI = monitor DPI), in
    window space: the island body is `Island::body_rect_at(cx)`.
* **Frame clock**: `window.rs`. A thread waits on the island display's vblank
  (`IDXGIOutput::WaitForVBlank`; DwmFlush or a steady timer as fallbacks) and
  posts `WM_APP_FRAME`. Timestamps are phase-locked to the display
  (`poni_core::frametime`), and each frame is stamped with the vblank it will
  be shown on, so every animation step is a whole number of refresh periods
  (smooth at 60, 144 or 240 Hz). A morph that starts from rest advances one
  refresh on its first frame. Morphs log a `motion` line (frames, fps,
  hitches, worst gap) for the first 20, then only when frames were dropped.
* **Idle = no frames**: frames are produced only while the island animates,
  a page calls `ui.request_anim()`, input arrives, or a live activity is
  showing. Real motion runs on every vblank; ambient motion on every n-th
  (the equalizer near 60 fps, a drifting progress bar near 30). Otherwise the
  frame clock thread is parked and one-shot timers wake the UI for the next
  visible change (countdown second, HUD expiry, minute tick). The Diorama
  theme's resting picture is painted with that minute tick, the one the
  clock already wakes for, and kept as an image until something it shows
  changes; its glass ball's roll (at sunset, at sunrise and when the theme
  is picked) asks for about a second and a half of frames, and a slide of
  it by hand a frame each time the pointer moves and a few tenths of a
  second more as it rolls on. One thing
  that can read at rest is the System page's kept minute, and only once the
  System add-on is on (`Settings::system_history_on`: the add-on, and
  `system_history`, on by default): a light reading a second, about 0.35 ms
  of CPU. It rests while the session is locked or the display is off, and on
  battery saver (`poni_core::sysmon::reads`). The AI tab's heads-up notices,
  once switched on, also read a few small files every 5 minutes and rest the
  same way ([AI usage](#ai-usage)). See "Keep it light" in AGENTS.md.
* **Window**: `WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`.
  It never takes focus on click; text fields temporarily drop NOACTIVATE
  (`Command::FocusText`) and give focus back afterwards.
* **Helper window** (hidden): tray icon, AppBar registration (full-screen
  notifications), `WM_POWERBROADCAST`.
* **Step aside** (Settings › Over maximized windows, on by default): the
  full-screen watcher also keeps the app windows whose top edge is at the
  top of the island's monitor, within 8 DIPs (maximized, snapped or dragged
  up; one placed lower keeps its title below the island), as
  `AppEvent::TopWindows`, from the foreground and location WinEvents it
  already listens to (no polling). Each frame the app checks whether one is
  under where the island rests (`activities::resting_mode`'s geometry) and,
  if so, rests as `Mode::Aside`: the Hidden look's invisible strip until the
  pointer reaches it. Pop-ups, notices and a new song's title still drop
  down; over a full-screen app the full-screen choice decides.

## Contracts

### Pages (`crates/poni/src/pages/*.rs`)

```rust
pub fn height(st: &AppState) -> f32;                      // content height in DIPs
pub fn draw(ui: &mut Ui, st: &mut AppState, area: Rect);  // draw + handle input
```

* `area` is the content rect below the header (x/y absolute in canvas DIPs);
  its width is `settings.expanded_width - 2*PAD` (default 620 - 36 = 584).
* Immediate mode: `ui.button(id, rect) -> Resp { hovered, pressed, clicked, rclicked, drag }`.
  Ids from `wid("name")` / `wid_n("row", i)`; must be unique per frame.
  A click arrives on the frame after mouse-up (the app repaints automatically).
* Widgets: `icon_button`, `pill`, `progress_bar` (returns seek fraction),
  `text_input` / `text_input_row` (return submitted/cancelled), `wheel_in(rect)`.
* Drawing: `ui.c` is a `Canvas`: `fill_rrect`, `stroke_rrect`, `fill_circle`,
  `ring`, `arc`, `line`, `text(s, rect, &TextStyle)`, `measure`, `image`
  (`image_exact` for a picture painted for the very pixels it covers, as
  Diorama's: drawn unsmoothed), `icon(Icon, rect, color)`, `clip/unclip`,
  `with_alpha`.
* Text: `TextStyle::new(size).weight(Weight::Semibold).color(c).center()/.right().tabular().wrap().top()`.
  Single-line text is ellipsized automatically.
* Colours: `poni_core::geom::palette` (island is pure black; text is white at
  0.96 / 0.62 / 0.50, disabled 0.30; accents GREEN, ORANGE, RED, BLUE, CYAN,
  PURPLE, YELLOW).
* Type scale: `gfx::ts` (11 / 12 / 13 / 15 / 18 / 30 / 50) via `TextStyle::caption()`,
  `footnote()`, `body()`, `headline()`, `value()`, `display()`, `hero()`. Nothing below 11.
* Buttons: `ui.pill(id, rect, label, icon, PillStyle::Utility | Neutral | Primary(c) | UtilityAccent(c))`
  at `PILL_SMALL` (28) or `PILL_REGULAR` (34) height, `PILL_GAP` 8 apart.
* AI (`pages/usage.rs`) is a core tab right after Focus (`PageKind::Ai`): a card
  per AI service on the computer and the Services list; the readings come
  from `services::usage` through `AppEvent::Usage` into `st.usage`, and the
  page asks for refreshes, keys and inference.oyenza.com's connect through
  `Command::Usage`. See [AI usage](#ai-usage).
* The Settings window, called Advanced settings: every setting in a window of its
  own, a sidebar of sections (General, Appearance, Island, Music and lyrics, Pop-ups,
  Tabs, Add-ons, Focus, Prayer times and Caffeine while their add-ons are on, AI usage, Oyenza
  account, About). The Settings page's last row and the menu's Advanced settings…
  open it (`Command::OpenSettings`, `MenuCmd::ShowSettings`), and the island closes
  as it opens (`App::show_settings`), so the open island never sits over it. Its
  content is shared (`settings_window.rs`, a `View` both apps draw): a section is a
  list of `Block`s (rows of `Item`s: a switch, a picker, a stepper or a button), and
  a click comes back as an `Act` that `settings_window::apply` turns into the setting
  and `Command::SaveSettings`. It draws with the pages' widgets on the same `AppState`
  (Add-ons draws the Add-ons page itself, Oyenza account the Settings page's
  account row), light or dark as the system is: its own surfaces from `Surfaces`,
  everything on them through `look::glass(light)`, which turns the island's white
  ink dark on the light window. It draws only when its input or what it shows
  changes (`dirty` from `settings_changed` and the events it shows), never on the
  frame clock, and closing it drops the window, its renderer and its pixels.
  On Windows (`settings_host.rs`) it is a borderless layered window with its own
  software `Gfx` (`Gfx::software_only`), drawn synchronously on its messages
  (`App::paint_settings`); empty parts of the card move it (`HTCAPTION`), Esc
  closes it, and `WM_SETTINGCHANGE` rereads light or dark. On the Mac
  (`mac/settings_host.rs`) it is a real `NSWindow` with the system's title bar
  buttons over the sidebar (transparent title bar, full-size content view), its
  view drawn in `drawRect:` (`App::draw_settings`); its commands run with the next
  frame, empty parts move it (`performWindowDragWithEvent:`), ⌘W closes it, and the
  menu bar item has Advanced settings… (⌘,).
* Settings (`pages/settings.rs`) has no tab (`PageKind::tabbed`): the gear right of
  the tabs opens it, and pressing it again goes back. It has the everyday settings,
  the ones the tray menu also has, and last, under a line, Advanced settings (the
  Settings window); a new version's Update sheet takes its rows' place. It changes
  what the menu changes: settings through `Command::SaveSettings` (applied as a tray
  change is), Start with Windows through `Command::SetAutostart` (read and set off
  the UI thread).
  Its Tabs row takes Music, Today, Shelf, Tasks or Focus off the tab row
  (`settings.hidden_tabs`, `PageKind::HIDEABLE`): `pages::tabs` leaves them out
  except while their page is open (a dropped file still opens the Shelf), and
  `pages::first_tab` is where the island goes when its page leaves the row.
* Add-ons (`pages/addons.rs`) is the last tab, a "+" (tiles with a plus): one row
  per add-on the app has (`pages::addons::OFFERED`: every one in
  `poni_core::addons::ALL` on Windows, Japanese readings on the Mac) with a switch. Switching one flips
  `settings.addons` through `Command::SaveSettings`; `App::settings_changed` tells
  `services::addons`, which downloads the files (on) or deletes them (off) and
  reports through `AppEvent::Addon` into `st.addons`.
* Prayer (`pages/prayer.rs`) is a tab only while Prayer times is on (`AppState::prayer_on`):
  the next prayer, today's times, qibla, the sound and the countdown switch, and
  a place picker. The app (`App::prayer_*`) reads the add-on's `places.json` and asks
  `services::location` where the PC is (`pages::prayer::located`: the nearest place,
  the point never saved). Cities abroad are looked up online (`services::cities`,
  `Command::GetCities` -> `AppEvent::Cities`, a thread per file): the picker asks for
  the file of the two letters typed, a location away from Kemenag's places for the
  5-degree squares around it, and both are dropped when done (`st.prayer.cities`).
  A city picked or found is saved as its own few lines (`settings.prayer.world_place`),
  so its times need nothing online; and in `tick` turns prayer times that just passed into a notice plus the tone or
  the adzan (`services::adzan`, WinRT MediaPlayer without media controls).
  `activities` shows the minutes before each prayer (`Activity::Prayer`).
* Stocks (`pages/stocks.rs`) is a tab only while the Stocks add-on is on
  (`AppState::stocks_on`; built in, nothing to download): the IHSG and up to
  ten IDX stocks as Apple's Stocks lays them out on a Mac, the list on the
  left (the day's line against the previous close, the price, a change pill
  that switches between percent, points and market cap) and the picked one
  on the right (a chart over 1D, 1M, 6M or 1Y that morphs from one line into
  the next, a scrub under the pointer, the day's numbers), with a search to
  add a stock and an edit mode to remove and reorder them. The list is
  `store.stocks` (`poni_core::stocks::Watchlist`); the prices come from
  oyenza.trade's `/dashboard/api/live/` (`watch`, `names`, `chart`) through
  `services::stocks`, one thread started the first time the page opens,
  which asks only while the page is on screen and someone is at the computer
  (`pages::stocks::watch`, `App::set_stocks_watch`), as often as the answer
  says a fresher one comes (15 s while IDX trades, 10 minutes while it's
  shut), with `If-None-Match`. Parsing, formats, the search and the chart's
  arithmetic are in `poni_core::stocks`; the prices stay in memory
  (`AppState::stocks`).
* Caffeine (`pages/caffeine.rs`) is a tab only while the Caffeine add-on is
  on (`AppState::caffeine_on`; built in, nothing to download): the drinks the
  person adds, a chart of the caffeine still in the body from 06:00 to 06:00,
  and the day's last call, the latest time the usual drink can go in and leave
  at most `bed_limit_mg` (35 mg) at bedtime. An espresso drink is its shots
  times its beans' mg (`Bean::mg_per_shot`), any other drink servings of a
  fixed size (`Kind::mg_each`); a drink's time starts at now and moves when its
  dot is dragged. The drinks are `store.caffeine` (`poni_core::caffeine::Log`,
  the last 14 days) and the choices `settings.caffeine` (`caffeine::Prefs`);
  the curve, last call and the reminder's time and words are in
  `poni_core::caffeine`, with every number's source in docs/caffeine.md. The
  reminder, 30 minutes before last call, is a notice in `tick` at
  `caffeine::reminder_at`, nothing running in between. Nothing goes online.
* Downloads (`pages/downloads.rs`) is a tab only while the Downloader add-on
  is on and its tools are in place (`AppState::downloader_on`; Windows and
  the Mac, not in the Microsoft Store build, `autostart::packaged`): a link field,
  Video or Sound, Download, and the downloads under it with Stop, Open and
  Show in folder. yt-dlp does the work, with QuickJS-ng for YouTube's
  JavaScript and a minimal FFmpeg (`tools/build-ffmpeg-min.sh`) to join
  picture and sound; all three are the add-on's files (`addons/downloader/`
  and `addons/downloader-mac/`, each app its own builds, docs/downloader.md). `poni_core::ytdlp` has the arguments yt-dlp runs with
  and what each line it prints means, tested against its real output;
  `poni_core::ytdlp_info` reads what a link holds, for the preview; and
  `poni_core::downloads` keeps the jobs (two at once, the rest queued, in
  memory only) and what the closed island's pill shows while they run
  (`downloads::Pill`). `services::downloader` starts with the first download
  and runs one yt-dlp per job with `CREATE_NO_WINDOW` inside a job object (on
  the Mac, which runs the same file, as the leader of a process group of its
  own), so Stop or quitting ends yt-dlp and the QuickJS and FFmpeg it
  started; a thread per job reads its lines into `AppEvent::Download` and
  ends with it. The app's side (`app_downloads.rs`, and the Mac's twin
  `mac/app_downloads.rs`) starts queued jobs as places free up and puts
  finished files, saved to the Downloads folder, on the Shelf.
* Notifications (`pages/notifications.rs`) is a tab wherever the copy can
  read notifications (`AppState::notify_can`, the Store copy) until its chip
  in Settings' tabs row switches it off (`AppState::notifications_on`; on
  by default, not an add-on): what Windows allows
  (`AppState::notify_access`, with Allow or Windows settings), the apps
  that sent a notification since it came on with a switch each, and
  whether a notice shows who it's from and the message
  (`settings.notifications`, `poni_core::notifications`). Windows'
  notification listener (`services::notifications`) needs a package
  identity, so only the Store copy listens; its NotificationChanged event
  brings each new notification (no polling), and `pages::notifications::
  message_notice` turns one from an app that's on into a notice whose Open,
  or a click on it, opens the app (`shell::open_app`, the Apps folder).
* IELTS is taken down for now (`poni_core::addons::TAKEN_DOWN`, 5 Dec 2026):
  it has no row on the Add-ons page and `Settings::addon_on` never says it's
  on, so it has no tab and the code below is asleep until it comes back.
  IELTS (`pages/ielts.rs`) is a tab only while the IELTS add-on is on
  (`AppState::ielts_on`; built in, nothing to download): Oyen as an IELTS
  Speaking examiner through the Oyenza account (catat-server's
  `/island/ielts/*`). The session is `poni_core::ielts::Coach` in
  `AppState::ielts`, a state machine the app drives with what happened (a
  reply, a clip that ended, a tap, the clock, the page coming and going) and
  that answers with `Effect`s the app carries out (`App::ielts_do`): calls
  on `services::ielts`'s worker thread (`poni-ielts`, started by the first
  call, gone once the page is closed with nothing in flight; the PC's Oyenza
  key read there), Oyen's clips on `services::voice` (WinRT MediaPlayer
  without media controls, like the adzan), the answer on `services::mic`
  (WASAPI shared-mode capture on a `poni-mic` thread that exists only while
  recording, turned into 16 kHz mono WAV by `poni_core::ielts::Downmix`),
  music paused and played again, and files deleted once used
  (`%LOCALAPPDATA%\Poni\ielts\`). The page holds the island open while a
  session runs. The self-test plays one turn against a server of its own on
  127.0.0.1 (`ielts-turn`). On the Mac the page says it's coming (its audio is
  `mac/services/{mic,voice}.rs`, wired in next).
* Notes (`pages/notes.rs`) is a tab only while the Meeting notes add-on is
  on (`AppState::notes_on`; Windows and the Mac; built in, nothing to download): one
  click and Oyen listens to a meeting, then the Oyenza account writes its
  notes (catat-server's `/island/notes/*`). `poni_core::notes` holds the
  page's moments (`Taker` in `AppState::notes`), the mix, the calls'
  answers and the Markdown. `services::notes` records on a `poni-notes`
  thread that exists only while recording: the default microphone and the
  default playback device's own sound (WASAPI loopback, opened by
  `services::mic::open_endpoint`), mixed onto one 16 kHz mono track by the
  clock (`notes::Mixer`: loopback sends nothing while nothing plays) and
  written as five-minute WAV parts in `%LOCALAPPDATA%\Poni\notes\`; a new
  default device (a headset plugged in) is followed. After Stop, a
  `poni-notes-send` thread, only while a meeting is handed over, sends the
  parts (`Client::post_bytes`), asks every 4 s until the notes are
  written, saves them as Markdown in `Documents\Oyenza Studio\Notes` and
  deletes the audio, which is kept for Try again until then. The closed
  island shows Oyen listening (`Activity::Notes`, ambient frames while it
  shows). The Mac runs the same `services::notes` with its own two sources
  (`mac/services/capture.rs`): the default input device, and the Mac's
  own sound through a Core Audio process tap (macOS 14.2 and later; the
  tap's functions looked up at run time) in a private aggregate device,
  each an IOProc feeding a queue `poni_core::ielts::Downmix` turns into
  16 kHz mono; `mac/app_notes.rs` is the app's side, as `mac/app_ielts.rs`
  is the IELTS coach's (`mac/services/mic.rs` and `voice.rs`: AVAudioRecorder
  and NSSound). All notes, in the page's corner in every state but
  listening, is the notes folder as a list (`poni_core::notes_library`: a
  file's name and first two lines are its row; `services::notes::library`
  reads them when the list opens, a row changes or a meeting's notes are
  saved, never at rest; the meeting on its way is the row on top, drawn
  from `st.notes`, not from the folder; `NotesUi` in `st.ui.notes_page`
  holds it while it shows): search, open, copy, show in folder, a new
  title (`library_rename`: the file's first line and its name, the date
  kept) and the bin (`shell::trash`, `mac/services.rs` `trash`). While Oyen
  listens with live words, the page can ask him about the meeting so far
  (`poni_core::notes_ask`): the live words' worker hands its final words
  and the question to a `studio-notes-ask` thread that lives for the one
  call (`POST /island/notes/:id/ask`), and the answer lands on the worker's
  board for the page (`LiveWords::asked`); the line and the recording are
  never held up, and nothing of it is kept. Live translation (the page's
  third choice, `Settings::notes_translation`: Chinese to English) is the
  same line with one more thing asked in its first message
  (`notes_live::start_message`), once the server's answer to the new
  meeting says it takes translated ones; the pieces of translation come
  back between the words, and `Live::lines` keeps each sentence over its
  own (`Line::tr`), for the page, the hand-over and the saved transcript.
  It adds no thread, timer or call of its own.
* Timed page changes (an Undo pill lapsing) report their deadline through
  `pages::next_wake` so the app wakes exactly then instead of polling.
  `st.accent` = Windows accent (lightened); `st.media_accent()` = album-art colour.
* Continuous animation: call `ui.request_anim()` while something must move
  every frame (lyrics scroll, progress bar while playing). Never animate idle.
* Side effects: push `Command`s (`st.cmd(...)`, `st.media_cmd(...)`, `st.save()`,
  `st.chime()`, `st.notify(...)`). Never call services from pages.
* Transient page state lives in `st.ui` (`PageUiState`); add-only requests for
  new fields go through the lead.

### Services (`crates/poni/src/services/*.rs`)

* `start(sink: EventSink) -> windows::core::Result<Self>`; failures are logged
  and the feature is skipped. Never panic, never block the UI thread.
* Talk to the UI only through `sink.send(AppEvent::…)` (see `events.rs`).
* COM on worker threads: initialise with `CoInitializeEx(None, COINIT_MULTITHREADED)`.
* WinRT async: call `.get()` only on worker threads.

### Events (`events.rs`) and commands (`commands.rs`)

`AppEvent` = everything services report. `Command` = everything pages request.
`app.rs` maps both onto `AppState` and service calls.

## Files

| File | Owner area |
|---|---|
| `app.rs` | message loop, island state machine, input, timers, commands |
| `activities.rs` | collapsed modes + their geometry and drawing |
| `oyen.rs` | Oyen: draws `poni_core::oyen` frames peeking over the island's edge in his theme (idle, beside the clock, in the media pill), and in every theme as the Oyenza tab's icon (`oyen::tab`: he rises into the tab and waves as the island opens, blinks and flicks an ear now and then, watches the pointer over the tab row, hops when his tab is picked) |
| `pill/*.rs` | the Pill theme (`Theme::Pill`, `look::PILL` with `Shape::Pill`): the island floats `pill::TOP_GAP` below the top edge (`Island::set_floating`); `shape` draws the floating outline, shadow and hit area, `motion` its springs, and one module per surface (`idle`, `status`, `media`, `lyric`, `live`, `hud`, `notice`, `expanded`, `music`) behind hooks in `activities.rs` and `pages` that fall back to Classic's drawing. The Diorama theme (`Theme::Diorama`) is this island too, so `pill::on` is true for both; `diorama` is its resting pill, the app's side of `studio_diorama`'s picture: the moment (the clock, the sun's times, the battery), the glass ball's roll, its slide by hand (`grab`, `slide`, `let_go`; the ball is a widget, `BALL_ID`, that the press handlers on both platforms ask first), the side of the day a hand left it on (`night`, which the whole theme's look follows), and the painting kept between frames |
| `gfx.rs`, `icons.rs`, `ui.rs`, `island.rs`, `window.rs` | rendering/UI foundation |
| `state.rs`, `events.rs`, `commands.rs` | shared contracts |
| `pages/*.rs` | expanded pages |
| `last_call.rs` | the Caffeine add-on's reminder: the minute it shows (`poni_core::caffeine::reminder_at`, worked out again only when the drinks, the settings or the day change), once a day, as a notice from `tick`; the app's wake time includes it; nothing runs in between |
| `services/*.rs` | media (Apple Music's own progress slider and back button through UI Automation in `applemusic_ui`: it declines both from Windows' media controls), lyrics/http, audio, bluetooth, fullscreen, clipboard (plain-text read and write for paste and the Apple Music token; nothing watches it), imaging, ielts (the IELTS page's calls, microphone and voice, only while that page is open or a session runs), mic (WASAPI capture, only while recording), notes (Meeting notes: the microphone and the PC's own sound, only while recording; the hand-over to the server, only after Stop until the notes are saved), voice (Oyen's clips, only while one plays), oyenza, power, sound, stocks (the Stocks page's prices from oyenza.trade, only while the page is open), notifications (Notifications: Windows' notification listener, in the Store copy only, event-driven while it is on and Windows allows it), sysstats, usage (the AI tab's readings: each service's own sign-in files and server, only while the tab is open or the heads-up notices are on; see [AI usage](#ai-usage)), phonedrop (started and stopped by the Shelf's phone panel), sysmon (the System page's readings: each second while the page is open or a game's readout shows, a light reading a second for the kept minute while it's closed; all of it rests while nobody is at the PC, the kept minute also on battery saver; while the page is open on a desktop it also loads NVML for an NVIDIA card's watts and reads a power supply that reports over USB, both closed with the page), psu (that power supply: found among the HID devices by its USB ids, read with requests only, replies matched to them), addons (add-on files: downloaded from their GitHub pre-release, or a tool's own release for the Downloader's yt-dlp and QuickJS-ng, when an add-on is switched on, checked against the size and SHA-256 in `poni_core::addons`, deleted when it is switched off; asleep otherwise), downloader (the Downloader's yt-dlp: one per download, without a window, in a job object that ends it and what it started; nothing between downloads), frames (Show over games' frame count: a real-time event tracing session of the game's Present calls, only while the readout shows; the one-time OK that lets the app read it is `poni.exe --allow-fps <SID>`, run elevated) |
| `settings_window.rs`, `settings_host.rs` | the Settings window: its sections, rows and drawing (shared with the Mac), and the Windows window that shows them |
| `dragdrop.rs`, `shell.rs`, `tray.rs`, `autostart.rs` | OS integration |
| `version.rs` | which build this is for the menu's About line: the version, and from `build.rs` release, test build (commit) or local build, and the day CI built it |
| `updates.rs` | new versions, the app's side: when to read the update file (`update.json` remembers), the island's notice ("Update available x", Hide), the offer the menu and Settings show, and on Windows the new version's Setup (downloaded first, run with `/S /reopen` now or before the next start); the Update sheet it opens is drawn by `pages/settings.rs` (rules in `poni_core::update`, the read and signature check in `services/update.rs`; docs/updates.md) |
| `selftest.rs` | `poni.exe --selftest <dir>` scripted screenshots for CI |

## Data

* Settings: `%APPDATA%\Poni\settings.json` (created with defaults; tray → "Open settings file", or the Settings window's About).
* Data (tasks, shelf, focus stats, the Stocks list, the Caffeine drinks): `%APPDATA%\Poni\data.json`. Drinks logged by the old Water page stay in it untouched (`water`).
* Cache + log: `%LOCALAPPDATA%\Poni\` (`lyrics\*.json`, `poni.log`), plus the Apple Music
  token sealed with DPAPI (`apple-music-token.bin`) and the web player's public
  developer token (`apple-music-web.json`).
* Phone drop: received files go to `Downloads\Oyenza Studio` (`paths::phone_inbox_dir`),
  staged in a `.oyen-poni-incoming-<n>` folder there until every file of a send has arrived.
* Oyenza (optional): the sign-in, this PC's own key, sealed with DPAPI
  (`%LOCALAPPDATA%\Poni\oyenza-link.bin`; `oyenza-revoke.bin` while a sign-out
  still has to reach the server). The worker (`services/oyenza.rs`) asks
  api.oyenza.app on its own thread, paced by the PC's use and power, and
  checks the tab's day list every 15 s only while the tab is on screen
  (`App::set_oyenza_watch`, beside the System page's sampler); words,
  parsing and cadence are in `poni_core::oyenza`, the tab in `pages/oyenza.rs`.
  The Today page's days (`GET /island/day?days=35`: today and the next five
  weeks of Google Calendar's events and the flights from Gmail that the person
  switched on in oyenza.app) are asked for when Today opens and every 5
  minutes while it stays (`App::set_today_watch`); reading them, the list's
  days and rows and each date's dots are in `poni_core::agenda`, the page in
  `pages/today.rs`, which keeps the stat tiles for a server without the day.
* AI usage (optional): keys typed into the AI tab and inference.oyenza.com's
  key, each sealed with DPAPI in its own file
  (`%LOCALAPPDATA%\Poni\usage-<name>.bin`; on a Mac an owner-only file in
  `~/Library/Application Support/Poni/`); which services are hidden or added
  and the notices switch in `settings.json` (`usage`); the readings in memory
  only. See [AI usage](#ai-usage).
* Caffeine (once switched on): the drinks in data.json (`store.caffeine`:
  each one's kind, shots or servings, beans, time and mg, the mg fixed when it
  was added; the last 14 days, at most 400) and the add-on's choices in
  settings.json (`settings.caffeine`: bedtime, half-life, the bedtime and day
  limits, the reminder, the beans the picker starts with). Both stay on the
  computer; nothing about them is sent.
* `PONI_HOME` overrides both (the self-test uses it).

## AI usage

The AI tab (`PageKind::Ai`, a core tab right after Focus) shows how much of
each AI coding plan on this computer is left (Codex, Claude Code, OpenCode Go,
Gemini CLI, Antigravity, Cursor, GitHub Copilot, Kimi Code, Z.ai, MiniMax, OpenRouter) and
the person's inference.oyenza.com balance once they connect it. What it reads,
service by service, in people's words: [docs/ai-usage.md](docs/ai-usage.md).

* **Readers** (`crates/studio-usage`): one file per service behind the
  `Provider` contract in its `lib.rs`, all pure, so each is tested on any OS
  against hand-made answers in `fixtures/<service>/` (loaded only in tests). `wants(dirs)` names what to read first: a file (`Want::File`,
  refused past its `max`), a log's last lines (`Want::Newest`), a piece of a
  file too big to read whole (`Want::Range`: Cursor's SQLite store, walked a
  page at a time, about ten 4 KB pieces a refresh and never the whole file,
  opened shared for writing, nothing kept between refreshes), a Mac
  keychain item (`Want::Keychain`) or a key typed into the tab
  (`Want::Secret`). `next(cx, replies)` gets what was read and the answers so
  far, and returns more to read (`Step::Read`, at most `MAX_READS` wants a
  refresh), a request (`Step::Fetch`, at most `MAX_FETCHES` a refresh, none
  under `Reach::Local`), a program (`Step::Run(Cli)`, at most `MAX_RUNS` a
  refresh, none under `Reach::Local`: Antigravity's numbers are answered to
  its own `agy` only, so the reader asks the app to run `agy --version` and
  `agy -p /usage`; `Cli` is a fixed list, the app knows each command line,
  and the answer comes back as a `Reply`) or the result (`Step::Done`): a `Snapshot` (plan,
  masked account, `Window`s with their resets, balance, spend, days) or a
  `Trouble` the tab says in plain words. The rules at the top of `lib.rs` bind
  every reader: read only, never refresh another app's sign-in, a sign-in
  goes only to its own service's server and never into the log, an error or
  a snapshot, ask as Oyenza Studio (never another app's `User-Agent`), and
  unknown is not zero. `alerts.rs` turns a service's readings into heads-up
  notices (near, out, back after a reset); `oyenza.rs` also holds
  inference.oyenza.com's device connect (start, poll, the read-only `oyis_`
  key, disconnect). Its test-server variable, `PONI_INFERENCE_URL`, takes
  `https://` anywhere but plain `http://` only for this computer (`localhost`,
  `127.0.0.1`, `[::1]`), since the key goes wherever it points.
* **Built for size**: the readers are their own crate so the release profile
  can build them at opt-level "s": they parse for moments every few minutes,
  never in a frame. They use poni-core's dates and SHA-256, and the device
  code helpers the oyenza.app sign-in uses (`poni_core::oyenza`).
* **Worker** (`services/usage.rs`, which the Mac app runs too through
  `#[path]`): one thread, started the first time the tab opens or the notices
  are switched on (`Services::usage_watch`), that sleeps on a condvar at zero
  CPU unless `Watch { open, notices }` says someone wants it. It serves the
  wants (files within their size caps, the Mac keychain through
  `/usr/bin/security`, sealed secrets), runs the programs a reader asks for
  (`mac/services/agy.rs`: a process group of its own at lowered priority, in
  a private folder that goes when the run ends, 30 s at most, output capped
  and never logged, anything it leaves running ended; it never opens a
  browser, since that folder comes first on its PATH with an `open` and an
  `xdg-open` that only note the ask and fail, and `BROWSER` names them too;
  a run that asks for a sign-in is stopped at once and held until Refresh;
  only for a look the person is there for, never for the notices alone, and
  after every other service, `look_order`, so their cards don't wait), makes
  the requests with an HTTP
  client of its own (`Client::private`: no redirects, no cookies, no disk
  cache), keeps the last good snapshot per service, and reports
  `AppEvent::Usage` into `st.usage` (`UsageState`). The page's commands
  (`Command::Usage`) reach it as `UsageCmd`: Refresh, SetKey / ClearKey,
  Connect / CancelConnect / Disconnect; Hide and Show only change
  `settings.usage`.
* **Cadence**: the tab opening refreshes at once (at most once per 15 s of
  reopening), then every 60 s while it stays. A service is asked online only
  once its `min_gap_s` has passed since its last online ask (the reader's
  own, from 60 s for inference.oyenza.com to 300 s; docs/ai-usage.md lists
  them); otherwise the refresh is `Reach::Local`, which services with only
  online numbers skip. With the
  notices on and the tab closed: files every 5 minutes, online at most every
  10. A service that runs a program (`Provider::runs_programs`: Antigravity,
  whose gap is 15 minutes and counts a run like a request) is never run for
  the notices: its notices-only look is `Reach::Local`. A service that says
  Busy waits its Retry-After (else 5 minutes); one
  that gives no answer waits 1, 2, 5, then 10 minutes.
* **Rest**: `App::set_usage_watch`, checked each frame beside
  `set_today_watch`, tells the worker on every change: `open` = the AI tab is
  on screen, `notices` = `settings.usage.notices` and not on battery saver,
  both false while the session is locked or the display is off (and in the
  self-test). With both false nothing runs, and with the notices off (the
  default) there is no thread until the tab first opens.
* **Keys and data**: typed keys and the inference key are kept one file per
  name through `services::secret` (`usage-<name>.bin`: DPAPI on Windows, an
  owner-only file on the Mac), never in the settings or the log. The readings
  stay in memory (`st.usage`); `settings.usage` keeps only which services are
  hidden or added, the notices switch and the near line (`near_pct`, 80).
* **Page** (`pages/usage.rs`): a card per service with something to show
  (one not found, or waiting for a key nobody typed, stays off unless the
  person added it), the Services list (hide, show, typed keys, the inference
  connect code) and the notices switch; `pages::usage::picture` seeds sample
  state for the self-test and the Mac renders. Oyen never reacts to usage.

## Building

```
cargo test -p poni-core          # logic tests, any OS
cargo test -p studio-diorama     # the Diorama theme's picture, any OS
python3 tools/make_ja_dict.py    # rebuild the Japanese reading dictionary, fixes in tools/ja_dict_fixes.csv (--check compares)
cargo wcheck                     # type-check the Windows app from macOS/Linux
cargo wbuild                     # cross-build target/x86_64-pc-windows-gnu/release/poni.exe (needs mingw-w64)
cargo build -p poni --release    # on Windows (MSVC)
cargo mcheck                     # type-check the Mac app from Linux/Windows (no linker needed)
cargo build -p poni --release    # on a Mac: the Mac app (tools/make_mac_app.sh makes the .app and DMG)
```

## The Mac app

Built in slices (slice 1: the island, drawing, clock, timer and the menu bar
item; music, the Shelf, pop-ups and Oyenza sign-in came later). `main.rs` builds the shared modules (`activities`, `commands`,
`icons`, `island`, `oyen`, `pages`, `plog`, `png`, `state`, `ui`) for both
systems and takes the platform ones from `src/mac/` by `#[path]` on macOS, so
the Windows files are untouched.

| File | What |
|---|---|
| `mac/gfx.rs` | `Canvas` on Core Graphics + Core Text, call for call the Windows API: sRGB colours, the theme's look, SF Pro (or the embedded Outfit), images, icons, clips, shape masks, transparency layers for fades. Also `Bitmap` (offscreen) |
| `mac/window.rs` | A borderless, non-activating `NSPanel` above the menu bar (level 27, all Spaces), sized once for the largest island; its view draws (y down) and forwards input; a display link on the view paces frames at the screen's refresh (120 Hz on ProMotion). Dragged along the top edge (`Settings::island_x`, `poni_core::spot`; screens without a notch, and Pill's floating island around one), the app places it around the spot, keeping a notch in it too, and spans it across the screen during the drag (`App::place_window`, `App::place_island`) |
| `mac/app.rs` | The island's behaviour, ported from `app.rs`: hover lift, dwell to open, collapse delay, morphs and cross-fades, page switches, notices, the Pomodoro, settings and data. Clicks pass through to the apps below except over the island (the app toggles the panel's `ignoresMouseEvents` from global mouse-move monitors, which need no permission) |
| `mac/notch.rs` | The camera notch: the resting clock and live activities sit in the menu bar's line left and right of the camera, the resting eyes play hide and seek with it (`poni_core::peek`), Minimal and Hidden hide inside it, notices and the open island hang below it. Pill is the pill or the notch: it rests inside it (the eyes beside it) and everything else floats below it; dragged along the top edge, it floats at its spot and slides back to dock in the notch as it rests (`notch::detach`). Diorama is Pill's island here too, except at rest: its picture floats just below the notch, at the spot it was dragged to, instead of hiding inside it (Hidden still hides there) |
| `mac/menubar.rs` | The menu bar item (Oyen's mark as a template image) and its menu, also on a right-click of the island |
| `mac/settings_host.rs` | The Settings window: a real `NSWindow` (the system's title bar buttons over the sidebar) whose view draws the shared Settings content and forwards input; light or dark as the Mac is |
| `mac/render.rs` | `poni --render <dir> [--theme oyen] [--notch]`: every state with sample data as PNGs, offscreen (CI's way to look at the Mac drawing; the runners have no notch) |
| `mac/clock.rs`, `paths.rs`, `events.rs`, `services.rs`, `dragdrop.rs` | Local time, `~/Library` folders, the event channel (drained on the main queue), the accent colour, links, clipboard, sounds |
| `mac/services/media.rs`, `mediaremote.rs` | What plays: macOS's own now playing (browsers, Spotify, Music, any player), read through the MediaRemote adapter (`third_party/mediaremote-adapter`, BSD-3), which `/usr/bin/perl` runs since macOS 15.4 answers Apple's own programs only; its stream runs while there is sound (Core Audio, `audio.rs`) or a track to show, `poni_core::mediaremote` reads it. Until it answers, Music and Spotify's own notifications and AppleScript |
| `mac/services/keychain.rs` | A sign-in kept in the Mac's keychain, for the AI tab (`Want::Keychain`; Claude Code's `Claude Code-credentials`): read with `/usr/bin/security find-generic-password` on the usage worker's thread, only while the AI tab is open and at most once per item each time it opens (the notices use that copy), a Deny kept until Refresh, the password never logged |

CI (`.github/workflows/mac.yml`, on `main` and `mac-*` branches) builds for
Apple Silicon and Intel, renders every state, runs the real window through a
few states with screenshots (`poni --smoke <dir>` writes where its window is
and waits for each screenshot), and packages `Oyenza-Studio-<version>-mac-unsigned.dmg` with the MediaRemote
adapter's framework built by CMake (ad-hoc signed; Developer ID signing and
notarization need the Apple secrets).

