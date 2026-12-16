//! The built-in display's brightness, for the island's brightness pop-up in
//! place of macOS's own (Settings › Pop-ups › Replace system brightness HUD,
//! off by default).
//!
//! macOS has no public call for it: DisplayServices, a private framework, has
//! one, and is opened with `dlopen` the first time the switch is on. A Mac
//! without it (or one where a call is missing) has no brightness pop-up and
//! the keys stay macOS's; nothing fails. External monitors are left alone:
//! only the built-in display counts.
//!
//! Changes made elsewhere (Control Center's slider, the keys while macOS
//! handles them) come from DisplayServices' own notification. Where that
//! can't be registered, the level is read in a short burst after each key
//! the island acts on, until it stops moving (macOS glides to a new level),
//! and never otherwise.

use crate::events::{AppEvent, EventSink};
use std::ffi::{c_char, c_void, CStr};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

type GetFn = unsafe extern "C" fn(u32, *mut f32) -> i32;
type SetFn = unsafe extern "C" fn(u32, f32) -> i32;
type CanFn = unsafe extern "C" fn(u32) -> bool;
type Callback = extern "C" fn(*const c_void, *const c_void, *const c_void, *const c_void, *const c_void);
type RegisterFn = unsafe extern "C" fn(u32, *const c_void, Callback) -> i32;
type UnregisterFn = unsafe extern "C" fn(u32, *const c_void) -> i32;

const FRAMEWORK: &CStr = c"/System/Library/PrivateFrameworks/DisplayServices.framework/DisplayServices";
/// `RTLD_LAZY`.
const LAZY: i32 = 1;

extern "C" {
    fn dlopen(path: *const c_char, mode: i32) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGGetOnlineDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
    fn CGDisplayIsBuiltin(display: u32) -> u32;
}

struct Api {
    get: GetFn,
    set: SetFn,
    can: Option<CanFn>,
    register: Option<RegisterFn>,
    unregister: Option<UnregisterFn>,
}

static API: OnceLock<Option<Api>> = OnceLock::new();

fn sym(h: *mut c_void, name: &CStr) -> Option<*mut c_void> {
    let p = unsafe { dlsym(h, name.as_ptr()) };
    (!p.is_null()).then_some(p)
}

/// DisplayServices, opened once on first use (None: not on this Mac).
fn api() -> Option<&'static Api> {
    API.get_or_init(|| {
        let h = unsafe { dlopen(FRAMEWORK.as_ptr(), LAZY) };
        if h.is_null() {
            pinfo!("brightness: no DisplayServices; the brightness keys stay macOS's");
            return None;
        }
        unsafe {
            let get = std::mem::transmute::<*mut c_void, GetFn>(sym(h, c"DisplayServicesGetBrightness")?);
            let set = std::mem::transmute::<*mut c_void, SetFn>(sym(h, c"DisplayServicesSetBrightness")?);
            let can = sym(h, c"DisplayServicesCanChangeBrightness").map(|p| std::mem::transmute::<*mut c_void, CanFn>(p));
            let register = sym(h, c"DisplayServicesRegisterForBrightnessChangeNotifications").map(|p| std::mem::transmute::<*mut c_void, RegisterFn>(p));
            let unregister = sym(h, c"DisplayServicesUnregisterForBrightnessChangeNotifications").map(|p| std::mem::transmute::<*mut c_void, UnregisterFn>(p));
            Some(Api { get, set, can, register, unregister })
        }
    })
    .as_ref()
}

/// The built-in display, while it's on (a closed MacBook with a monitor has none).
fn builtin() -> Option<u32> {
    let mut ids = [0u32; 16];
    let mut n = 0u32;
    if unsafe { CGGetOnlineDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut n) } != 0 {
        return None;
    }
    ids[..n as usize].iter().copied().find(|&d| unsafe { CGDisplayIsBuiltin(d) } != 0)
}

/// The display and DisplayServices, when its brightness can be read and set.
fn target() -> Option<(&'static Api, u32)> {
    let api = api()?;
    let d = builtin()?;
    if let Some(can) = api.can {
        if !unsafe { can(d) } {
            return None;
        }
    }
    Some((api, d))
}

fn read(api: &Api, d: u32) -> Option<f32> {
    let mut v = 0f32;
    (unsafe { (api.get)(d, &mut v) } == 0).then_some(v.clamp(0.0, 1.0))
}

/// The built-in display's brightness now (0..=1).
pub fn current() -> Option<f32> {
    let (api, d) = target()?;
    read(api, d)
}

/// Whether the brightness keys can be acted on now.
pub fn can_set() -> bool {
    target().is_some()
}

/// A brightness key: a step up or down (a quarter step with `fine`), as
/// macOS steps. Returns the new level, or None when there's nothing the
/// island can set (the key then goes on to macOS).
pub fn press(up: bool, fine: bool) -> Option<f32> {
    let (api, d) = target()?;
    let cur = read(api, d)?;
    let key = if up { super::audio::Key::Up } else { super::audio::Key::Down };
    let level = super::audio::stepped(cur, key, if fine { super::audio::FINE_STEP } else { super::audio::STEP });
    if unsafe { (api.set)(d, level) } != 0 {
        return None;
    }
    // The key's own pop-up says it; the notification that follows needn't again.
    LAST.store(level.to_bits(), Ordering::Relaxed);
    if !NOTIFIED.load(Ordering::Relaxed) {
        burst();
    }
    Some(level)
}

/// Whether DisplayServices' notification is registered (else `burst`).
static NOTIFIED: AtomicBool = AtomicBool::new(false);
/// The display registered for, to unregister it.
static WATCHED: AtomicU32 = AtomicU32::new(0);
static SINK: Mutex<Option<EventSink>> = Mutex::new(None);
/// The last level sent, so only changes are sent (bits of an f32; MAX: none).
static LAST: AtomicU32 = AtomicU32::new(u32::MAX);
/// A burst of reads is going (at most one).
static BURST: AtomicBool = AtomicBool::new(false);

/// The observer DisplayServices registers us as (any stable address).
fn observer() -> *const c_void {
    &NOTIFIED as *const AtomicBool as *const c_void
}

fn send_if_changed(level: f32) {
    let last = LAST.swap(level.to_bits(), Ordering::Relaxed);
    if last != u32::MAX && (f32::from_bits(last) - level).abs() < 0.005 {
        return;
    }
    if let Some(s) = SINK.lock().ok().and_then(|g| g.clone()) {
        s.send(AppEvent::Brightness { level, key: false });
    }
}

extern "C" fn on_change(_c: *const c_void, _o: *const c_void, _n: *const c_void, _obj: *const c_void, _info: *const c_void) {
    if let Some(l) = current() {
        send_if_changed(l);
    }
}

/// Without the notification: read every 100 ms after a key until the
/// level has held for a second (macOS glides to it), then stop.
fn burst() {
    if BURST.swap(true, Ordering::SeqCst) {
        return;
    }
    let ok = std::thread::Builder::new().name("brightness".into()).spawn(|| {
        let mut held = Instant::now();
        let mut last = current();
        while held.elapsed() < Duration::from_secs(1) {
            std::thread::sleep(Duration::from_millis(100));
            let now = current();
            if now.zip(last).is_none_or(|(a, b)| (a - b).abs() >= 0.002) {
                held = Instant::now();
            }
            last = now;
            if let Some(l) = now {
                send_if_changed(l);
            }
        }
        BURST.store(false, Ordering::SeqCst);
    });
    if ok.is_err() {
        BURST.store(false, Ordering::SeqCst);
    }
}

/// Follow the built-in display's brightness (`on`) or stop. Called on the
/// main thread, whose run loop delivers DisplayServices' notification.
pub fn watch(sink: &EventSink, on: bool) {
    let old = WATCHED.swap(0, Ordering::SeqCst);
    if old != 0 {
        if let Some(un) = api().and_then(|a| a.unregister) {
            unsafe { un(old, observer()) };
        }
    }
    NOTIFIED.store(false, Ordering::Relaxed);
    if let Ok(mut g) = SINK.lock() {
        *g = on.then(|| sink.clone());
    }
    if !on {
        return;
    }
    let Some((api, d)) = target() else {
        pinfo!("brightness: no built-in display whose brightness can be set");
        return;
    };
    LAST.store(read(api, d).map_or(u32::MAX, f32::to_bits), Ordering::Relaxed);
    match api.register {
        Some(reg) if unsafe { reg(d, observer(), on_change) } == 0 => {
            WATCHED.store(d, Ordering::SeqCst);
            NOTIFIED.store(true, Ordering::Relaxed);
            pinfo!("brightness: following the built-in display");
        }
        _ => pinfo!("brightness: no change notification; reading after each key instead"),
    }
}
