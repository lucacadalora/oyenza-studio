//! The island in place of macOS's own volume and brightness pop-ups
//! (Settings › Pop-ups › Replace system volume HUD, and brightness HUD; both
//! off by default).
//!
//! An event tap sees the keyboard's media keys (`NX_SYSDEFINED` events of
//! subtype 8, the ones macOS turns into its pop-up), does what the key asks
//! through Core Audio (`audio::press`) or DisplayServices for the built-in
//! display (`brightness::press`) and swallows the event, so macOS
//! shows nothing and the island's pop-up shows instead. A key the app can't
//! act on (an output that keeps its own volume, a key it doesn't replace)
//! goes on to macOS untouched.
//!
//! An event tap that can change events needs the Accessibility permission.
//! macOS is asked only when the switch is turned on; the tap starts once
//! the permission is there.
//!
//! Cost: nothing while the switch is off. While it's on, one thread that
//! sleeps in its run loop and wakes only for the media keys (the tap's mask
//! holds no other event type), plus, only after the switch is turned on
//! without the permission, a check once a second for at most three minutes
//! while the person answers macOS's question (macOS sends no notification
//! when it's granted).

use super::audio;
use crate::events::{AppEvent, EventSink};
use objc2_app_kit::{NSEvent, NSEventModifierFlags};
use objc2_core_graphics::CGEvent;
use objc2_foundation::{NSDictionary, NSNumber, NSString};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

type CFTypeRef = *const c_void;

/// `NX_SYSDEFINED`: the event type of the media keys.
const SYSDEFINED: u32 = 14;
/// `NX_SUBTYPE_AUX_CONTROL_BUTTONS`.
const AUX_BUTTONS: i16 = 8;
/// `kCGEventTapDisabledByTimeout` and `kCGEventTapDisabledByUserInput`.
const DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
const DISABLED_BY_INPUT: u32 = 0xFFFF_FFFF;
/// `kCGSessionEventTap`, `kCGHeadInsertEventTap`, `kCGEventTapOptionDefault`.
const SESSION_TAP: u32 = 1;
const HEAD_INSERT: u32 = 0;
const TAP_DEFAULT: u32 = 0;

/// `NX_KEYTYPE_*` (IOKit's ev_keymap.h).
pub const KEY_SOUND_UP: u32 = 0;
pub const KEY_SOUND_DOWN: u32 = 1;
pub const KEY_BRIGHTNESS_UP: u32 = 2;
pub const KEY_BRIGHTNESS_DOWN: u32 = 3;
pub const KEY_MUTE: u32 = 7;

/// How long a fresh permission question is waited on.
const ASK_WAIT: Duration = Duration::from_secs(180);

type TapCallback = unsafe extern "C-unwind" fn(*mut c_void, u32, NonNull<CGEvent>, *mut c_void) -> *mut CGEvent;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn CGEventTapCreate(tap: u32, place: u32, options: u32, mask: u64, callback: TapCallback, user: *mut c_void) -> CFTypeRef;
    fn CGEventTapEnable(tap: CFTypeRef, enable: bool);
    fn AXIsProcessTrusted() -> u8;
    fn AXIsProcessTrustedWithOptions(options: CFTypeRef) -> u8;
}

#[allow(non_upper_case_globals)]
extern "C" {
    fn CFMachPortCreateRunLoopSource(alloc: CFTypeRef, port: CFTypeRef, order: isize) -> CFTypeRef;
    fn CFMachPortInvalidate(port: CFTypeRef);
    fn CFRunLoopGetCurrent() -> CFTypeRef;
    fn CFRunLoopAddSource(rl: CFTypeRef, source: CFTypeRef, mode: CFTypeRef);
    fn CFRunLoopRun();
    fn CFRunLoopStop(rl: CFTypeRef);
    fn CFRelease(cf: CFTypeRef);
    fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
    static kCFRunLoopCommonModes: CFTypeRef;
}

/// What the tap replaces now (read by the tap on every key).
static VOLUME: AtomicBool = AtomicBool::new(false);
static BRIGHTNESS: AtomicBool = AtomicBool::new(false);
/// Bumped on every start and stop: a tap thread whose number is old ends.
static GEN: AtomicU32 = AtomicU32::new(0);
/// The live tap (a CFMachPort), for re-enabling it from its callback.
static TAP: AtomicUsize = AtomicUsize::new(0);
/// Key types seen once (logged once each: proof of which keys reach the tap).
static SEEN: AtomicU32 = AtomicU32::new(0);

struct Running {
    gen: u32,
    sink: EventSink,
    /// The tap thread's run loop, once it runs (retained).
    run_loop: usize,
}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

/// Whether this app may use an event tap that changes events.
pub fn trusted() -> bool {
    unsafe { AXIsProcessTrusted() != 0 }
}

/// macOS's question for the Accessibility permission (its own dialog, which
/// leads to System Settings). Returns whether the app has it already.
fn ask() -> bool {
    let key = NSString::from_str("AXTrustedCheckOptionPrompt");
    let yes = NSNumber::numberWithBool(true);
    let opts = NSDictionary::from_slices(&[&*key], &[yes.as_ref() as &objc2::runtime::AnyObject]);
    // NSDictionary is a CFDictionary (toll-free bridged).
    unsafe { AXIsProcessTrustedWithOptions(objc2::rc::Retained::as_ptr(&opts) as CFTypeRef) != 0 }
}

/// Replace the volume and brightness pop-ups or not. `asking`: the person
/// just turned one on, so macOS may ask for the permission now; at start an
/// app without it only says so in the log.
pub fn set(sink: &EventSink, volume: bool, brightness: bool, asking: bool) {
    VOLUME.store(volume, Ordering::Relaxed);
    BRIGHTNESS.store(brightness, Ordering::Relaxed);
    let on = volume || brightness;
    let mut g = match RUNNING.lock() {
        Ok(g) => g,
        Err(_) => return,
    };
    if !on {
        if let Some(r) = g.take() {
            stop(r);
        }
        return;
    }
    if g.is_some() {
        return;
    }
    let has = if asking { ask() } else { trusted() };
    if !has && !asking {
        pinfo!("mediakeys: no Accessibility permission; the system pop-ups stay until it's given");
        return;
    }
    let gen = GEN.fetch_add(1, Ordering::SeqCst) + 1;
    *g = Some(Running { gen, sink: sink.clone(), run_loop: 0 });
    let spawned = std::thread::Builder::new().name("mediakeys".into()).spawn(move || run(gen));
    if spawned.is_err() {
        pwarn!("mediakeys: no thread");
        *g = None;
    }
}

fn stop(r: Running) {
    GEN.fetch_add(1, Ordering::SeqCst);
    let tap = TAP.swap(0, Ordering::SeqCst);
    unsafe {
        if tap != 0 {
            CGEventTapEnable(tap as CFTypeRef, false);
            CFMachPortInvalidate(tap as CFTypeRef);
        }
        if r.run_loop != 0 {
            CFRunLoopStop(r.run_loop as CFTypeRef);
            CFRelease(r.run_loop as CFTypeRef);
        }
    }
    pinfo!("mediakeys: tap stopped");
}

fn current(gen: u32) -> bool {
    GEN.load(Ordering::SeqCst) == gen
}

/// The tap's thread: wait for the permission if need be, then run the tap
/// until `stop`.
fn run(gen: u32) {
    let t0 = std::time::Instant::now();
    while !trusted() {
        if !current(gen) {
            return;
        }
        if t0.elapsed() > ASK_WAIT {
            pinfo!("mediakeys: Accessibility not given; turn the switch off and on to ask again");
            if let Ok(mut g) = RUNNING.lock() {
                if g.as_ref().is_some_and(|r| r.gen == gen) {
                    *g = None;
                }
            }
            return;
        }
        // macOS says nothing when the permission is given: look once a second while the question is open.
        std::thread::sleep(Duration::from_secs(1));
    }
    let tap = unsafe { CGEventTapCreate(SESSION_TAP, HEAD_INSERT, TAP_DEFAULT, 1u64 << SYSDEFINED, on_event, std::ptr::null_mut()) };
    if tap.is_null() {
        pwarn!("mediakeys: no event tap (Accessibility permission out of date? remove Oyenza Studio there and add it again)");
        if let Ok(mut g) = RUNNING.lock() {
            if g.as_ref().is_some_and(|r| r.gen == gen) {
                *g = None;
            }
        }
        return;
    }
    let rl = unsafe { CFRunLoopGetCurrent() };
    {
        let Ok(mut g) = RUNNING.lock() else { return };
        match g.as_mut() {
            Some(r) if r.gen == gen => {
                r.run_loop = unsafe { CFRetain(rl) } as usize;
            }
            // Turned off while the permission was being given.
            _ => {
                unsafe {
                    CFMachPortInvalidate(tap);
                    CFRelease(tap);
                }
                return;
            }
        }
        TAP.store(tap as usize, Ordering::SeqCst);
    }
    unsafe {
        let src = CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0);
        CFRunLoopAddSource(rl, src, kCFRunLoopCommonModes);
        CGEventTapEnable(tap, true);
        pinfo!("mediakeys: tap on (volume {}, brightness {})", VOLUME.load(Ordering::Relaxed), BRIGHTNESS.load(Ordering::Relaxed));
        CFRunLoopRun();
        CFRelease(src);
        CFRelease(tap);
    }
}

fn sink() -> Option<EventSink> {
    RUNNING.lock().ok().and_then(|g| g.as_ref().map(|r| r.sink.clone()))
}

/// What a key event becomes: swallowed (the app did it) or passed on.
fn handle(key: u32, down: bool, fine: bool) -> bool {
    let vol = match key {
        KEY_SOUND_UP => Some(audio::Key::Up),
        KEY_SOUND_DOWN => Some(audio::Key::Down),
        KEY_MUTE => Some(audio::Key::Mute),
        _ => None,
    };
    if key == KEY_BRIGHTNESS_UP || key == KEY_BRIGHTNESS_DOWN {
        if !BRIGHTNESS.load(Ordering::Relaxed) {
            return false;
        }
        if !down {
            return super::brightness::can_set();
        }
        return match super::brightness::press(key == KEY_BRIGHTNESS_UP, fine) {
            Some(level) => {
                if let Some(s) = sink() {
                    s.send(AppEvent::Brightness { level, key: true });
                }
                true
            }
            None => false,
        };
    }
    if let Some(k) = vol {
        if !VOLUME.load(Ordering::Relaxed) {
            return false;
        }
        if !down {
            // The key's release: swallowed when its press was (the device can still be set).
            return audio::can_set(k);
        }
        return match audio::press(k, fine) {
            Some((level, muted)) => {
                if let Some(s) = sink() {
                    s.send(AppEvent::VolumeKey { level, muted });
                }
                true
            }
            None => false,
        };
    }
    false
}

unsafe extern "C-unwind" fn on_event(_proxy: *mut c_void, ty: u32, ev: NonNull<CGEvent>, _user: *mut c_void) -> *mut CGEvent {
    let pass = ev.as_ptr();
    if ty == DISABLED_BY_TIMEOUT || ty == DISABLED_BY_INPUT {
        // macOS turns a tap off that once answered too slowly: turn it back on.
        let tap = TAP.load(Ordering::SeqCst);
        if tap != 0 {
            unsafe { CGEventTapEnable(tap as CFTypeRef, true) };
        }
        return pass;
    }
    if ty != SYSDEFINED {
        return pass;
    }
    objc2::rc::autoreleasepool(|_| {
        let Some(ns) = NSEvent::eventWithCGEvent(unsafe { ev.as_ref() }) else { return pass };
        if ns.subtype().0 != AUX_BUTTONS {
            return pass;
        }
        let data1 = ns.data1() as u64;
        let key = ((data1 & 0xFFFF_0000) >> 16) as u32;
        let state = ((data1 & 0xFF00) >> 8) as u32;
        // 0xA a press (or its repeat), 0xB the release.
        let down = state == 0xA;
        if key < 32 && SEEN.fetch_or(1 << key, Ordering::Relaxed) & (1 << key) == 0 {
            pinfo!("mediakeys: key type {key} reaches the tap");
        }
        let mods = ns.modifierFlags();
        let fine = mods.contains(NSEventModifierFlags::Shift) && mods.contains(NSEventModifierFlags::Option);
        if handle(key, down, fine) {
            std::ptr::null_mut()
        } else {
            pass
        }
    })
}

#[cfg(test)]
mod tests {
    use super::audio::{stepped, Key, FINE_STEP, STEP};

    #[test]
    fn volume_steps_as_macos_does() {
        assert_eq!(stepped(0.5, Key::Up, STEP), 0.5625);
        assert_eq!(stepped(0.5, Key::Down, STEP), 0.4375);
        assert_eq!(stepped(1.0, Key::Up, STEP), 1.0);
        assert_eq!(stepped(0.0, Key::Down, STEP), 0.0);
        assert_eq!(stepped(0.5, Key::Up, FINE_STEP), 0.515625);
        // A level set elsewhere snaps to the grid first.
        assert_eq!(stepped(0.37, Key::Up, STEP), 0.4375);
    }
}
