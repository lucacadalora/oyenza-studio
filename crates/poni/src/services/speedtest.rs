//! Speedtest (an add-on, off unless switched on): ping, jitter and
//! download/upload speeds against a test server (`poni_core::speedtest`
//! beside the maths). One worker thread, started lazily the first time a
//! test is asked for; it sleeps on a condition variable at zero CPU until
//! then, and again the moment a test ends: nothing runs at rest, no timer,
//! no asks. A test is only ever started by pressing Go on the page, and
//! Cancel (or switching the add-on off, or leaving the page) stops it at
//! its next ask.
//!
//! Each phase keeps [`poni_core::speedtest::CONNECTIONS`] asks busy for
//! [`poni_core::speedtest::PHASE_SECS`], counting the bytes that come back
//! (download) or go out (upload) and throwing them away: the download asks
//! are 1 MB each and never held beyond the ask. The first
//! [`poni_core::speedtest::WARMUP_SECS`] of each phase don't count (slow
//! start). Progress goes to the page about four times a second while a
//! phase runs.

use crate::events::{AppEvent, EventSink};
use crate::services::http::{Client, MtaGuard};
use poni_core::speedtest::{self, Outcome};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const USER_AGENT: &str = concat!("OyenzaStudio/", env!("CARGO_PKG_VERSION"), " (+https://github.com/lucacadalora/oyenza-studio)");
/// One ask may take this long (a slow line's 1 MB, at the worst).
const ASK_TIMEOUT: Duration = Duration::from_secs(15);
/// The trace and the ping asks are small; this is plenty.
const SMALL_TIMEOUT: Duration = Duration::from_secs(8);
/// Bytes one ask moves either way.
const ASK_BYTES: u64 = speedtest::CHUNK_BYTES;
/// How often a running phase reports its live speed.
const REPORT_EVERY: Duration = Duration::from_millis(250);

/// Which part of a test is running.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Ping,
    Download,
    Upload,
}

/// What the worker tells the island.
#[derive(Clone, Debug)]
pub enum SpeedtestEvent {
    /// A test started.
    Started,
    /// A phase is under way, at `live_mbps` so far (0 until it counts),
    /// `frac` through it (0..=1); during Ping, `ping_ms`/`jitter_ms` are
    /// what the samples so far say (0 until the first lands).
    Phase { phase: Phase, live_mbps: f64, frac: f32, ping_ms: f64, jitter_ms: f64 },
    /// The test finished.
    Done(Outcome),
    /// The test couldn't run (why, in a few words).
    Failed(String),
    /// Cancelled from the page (or the add-on went off).
    Cancelled,
}

pub struct SpeedtestService {
    shared: Arc<Shared>,
}

impl SpeedtestService {
    pub fn start(sink: EventSink) -> std::io::Result<Self> {
        let shared = Arc::new(Shared {
            q: Mutex::new(Queue::default()),
            cv: Condvar::new(),
            cancel: AtomicBool::new(false),
        });
        let worker = shared.clone();
        std::thread::Builder::new()
            .name("poni-speedtest".into())
            .spawn(move || worker_main(worker, sink))
            .map_err(|e| std::io::Error::other(format!("could not start the Speedtest thread: {e}")))?;
        Ok(Self { shared })
    }

    /// Ask for a test now. False when one is already running (or queued).
    pub fn run(&self) -> bool {
        let mut q = self.shared.lock();
        if q.running || q.want_run {
            return false;
        }
        self.shared.cancel.store(false, Ordering::SeqCst);
        q.want_run = true;
        drop(q);
        self.shared.cv.notify_all();
        true
    }

    /// Stop the test under way at its next ask.
    pub fn cancel(&self) {
        self.shared.cancel.store(true, Ordering::SeqCst);
    }
}

impl Drop for SpeedtestService {
    fn drop(&mut self) {
        // The worker exits at its next wait; a test under way stops at its
        // next ask (the cancel flag) and the report goes nowhere. Never
        // join from the UI thread.
        self.shared.cancel.store(true, Ordering::SeqCst);
        let mut q = self.shared.lock();
        q.shutdown = true;
        drop(q);
        self.shared.cv.notify_all();
    }
}

#[derive(Default)]
struct Queue {
    /// A test is queued but the worker hasn't picked it up yet.
    want_run: bool,
    /// A test is running.
    running: bool,
    shutdown: bool,
}

struct Shared {
    q: Mutex<Queue>,
    cv: Condvar,
    cancel: AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.q.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn send(sink: &EventSink, ev: SpeedtestEvent) {
        sink.send(AppEvent::Speedtest(ev));
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
}

fn worker_main(shared: Arc<Shared>, sink: EventSink) {
    let _com = MtaGuard::new();
    loop {
        {
            let mut q = shared.lock();
            loop {
                if q.shutdown {
                    return;
                }
                if q.want_run {
                    q.want_run = false;
                    q.running = true;
                    break;
                }
                q = shared.cv.wait(q).unwrap_or_else(|p| p.into_inner());
            }
        }
        let cancelled = run_test(&shared, &sink);
        if cancelled {
            Shared::send(&sink, SpeedtestEvent::Cancelled);
        }
        shared.lock().running = false;
    }
}

/// Where the test runs: the public test host, or `PONI_SPEEDTEST_URL`
/// (a local server, for tests).
fn base_url() -> String {
    match std::env::var("PONI_SPEEDTEST_URL") {
        Ok(u) if u.starts_with("http") => u.trim_end_matches('/').to_string(),
        _ => speedtest::BASE.to_string(),
    }
}

/// A fresh tag for every ask, so no cache can answer from memory.
fn fresh() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64)
}

fn client() -> Result<Client, String> {
    Client::uncached(USER_AGENT).map_err(|e| format!("{e}"))
}

/// One whole test. True when it was cancelled along the way (the caller
/// reports that); a failure is reported here.
fn run_test(shared: &Arc<Shared>, sink: &EventSink) -> bool {
    let started_at = Instant::now();
    let base = base_url();
    let cancelled = || shared.cancelled();
    Shared::send(sink, SpeedtestEvent::Started);
    crate::pinfo!("speedtest: running against {base}");

    let client = match client() {
        Ok(c) => c,
        Err(e) => {
            Shared::send(sink, SpeedtestEvent::Failed(format!("Couldn't start: {e}")));
            return false;
        }
    };

    // Who answered, and from where (best effort: the numbers still count).
    let (mut colo, mut ip, mut loc) = (String::new(), String::new(), String::new());
    if let Ok(r) = client.get(&speedtest::trace_url(&base), SMALL_TIMEOUT) {
        if r.status == 200 {
            (colo, ip, loc) = speedtest::trace_server(&r.body);
        }
    }
    if cancelled() {
        return true;
    }

    // Ping: tiny asks, one after another, each reported as it lands so
    // the page's ping tile fills in live.
    let mut samples = Vec::with_capacity(speedtest::PINGS);
    let mut pings_sent: u32 = 0;
    for i in 0..speedtest::PINGS {
        if cancelled() {
            return true;
        }
        pings_sent += 1;
        let t0 = Instant::now();
        let url = speedtest::down_url(&base, 1_000, fresh());
        match client.get(&url, SMALL_TIMEOUT) {
            Ok(r) if (200..300).contains(&r.status) => {
                samples.push(t0.elapsed().as_secs_f64() * 1_000.0);
                let (ping_ms, jitter_ms) = speedtest::ping_stats(&samples).unwrap_or((0.0, 0.0));
                Shared::send(
                    sink,
                    SpeedtestEvent::Phase {
                        phase: Phase::Ping,
                        live_mbps: 0.0,
                        frac: (i + 1) as f32 / speedtest::PINGS as f32,
                        ping_ms,
                        jitter_ms,
                    },
                );
            }
            Ok(r) => {
                crate::pwarn!("speedtest: ping ask answered HTTP {}", r.status);
                break;
            }
            Err(e) => {
                if samples.is_empty() {
                    Shared::send(sink, SpeedtestEvent::Failed(format!("Couldn't reach the test server: {e}")));
                    return false;
                }
                break;
            }
        }
    }
    let Some(detail) = speedtest::ping_detail(&samples) else {
        Shared::send(sink, SpeedtestEvent::Failed("Couldn't reach the test server".into()));
        return false;
    };
    let (ping_ms, jitter_ms) = (detail.median_ms, detail.jitter_ms);
    if cancelled() {
        return true;
    }

    let download = phase(shared, sink, &base, Phase::Download);
    if download.cancelled || cancelled() {
        return true;
    }
    let upload = phase(shared, sink, &base, Phase::Upload);
    if upload.cancelled || cancelled() {
        return true;
    }
    if download.all_bytes == 0 && upload.all_bytes == 0 {
        Shared::send(
            sink,
            SpeedtestEvent::Failed("Nothing came back from the test server".into()),
        );
        return false;
    }
    let outcome = Outcome {
        ping_ms,
        jitter_ms,
        ping_min_ms: detail.min_ms,
        ping_avg_ms: detail.avg_ms,
        ping_max_ms: detail.max_ms,
        pings_sent,
        pings_lost: pings_sent.saturating_sub(samples.len() as u32),
        download_mbps: download.mbps,
        upload_mbps: upload.mbps,
        download_bytes: download.all_bytes,
        upload_bytes: upload.all_bytes,
        duration_secs: started_at.elapsed().as_secs_f64(),
        at_unix: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64),
        colo,
        loc,
        ip,
        bytes: download.all_bytes + upload.all_bytes,
    };
    crate::pinfo!(
        "speedtest: {:.1} ms ping, {:.2} down, {:.2} up Mbps ({outcome_bytes} bytes)",
        outcome.ping_ms,
        outcome.download_mbps,
        outcome.upload_mbps,
        outcome_bytes = outcome.bytes,
    );
    Shared::send(sink, SpeedtestEvent::Done(outcome));
    false
}

struct PhaseResult {
    mbps: f64,
    /// Every byte moved, warmup included (what the test cost).
    all_bytes: u64,
    cancelled: bool,
}

/// One busy phase: `CONNECTIONS` workers asking until the phase's seconds
/// are up, counting only what lands after the warmup.
fn phase(shared: &Arc<Shared>, sink: &EventSink, base: &str, kind: Phase) -> PhaseResult {
    let started = Instant::now();
    let deadline = started + Duration::from_secs_f64(speedtest::PHASE_SECS);
    let warmup_end = started + Duration::from_secs_f64(speedtest::WARMUP_SECS);
    let counted = Arc::new(AtomicU64::new(0));
    let all = Arc::new(AtomicU64::new(0));
    let last_report = Arc::new(AtomicU64::new(0));
    Shared::send(sink, SpeedtestEvent::Phase { phase: kind, live_mbps: 0.0, frac: 0.0, ping_ms: 0.0, jitter_ms: 0.0 });

    std::thread::scope(|scope| {
        for _ in 0..speedtest::CONNECTIONS {
            let counted = counted.clone();
            let all = all.clone();
            let last_report = last_report.clone();
            let shared = shared.clone();
            let base = base.to_string();
            let sink = sink.clone();
            scope.spawn(move || {
                let _com = MtaGuard::new();
                let Ok(client) = Client::uncached(USER_AGENT) else {
                    return;
                };
                // Upload asks all send the same throwaway body.
                let body = if kind == Phase::Upload { vec![0u8; ASK_BYTES as usize] } else { Vec::new() };
                while Instant::now() < deadline && !shared.cancelled() {
                    let moved = match kind {
                        Phase::Download => {
                            let url = speedtest::down_url(&base, ASK_BYTES, fresh());
                            match client.get_bytes(&url, ASK_TIMEOUT, ASK_BYTES * 2, |_| {}) {
                                Ok((status, bytes)) if (200..300).contains(&status) => bytes.len() as u64,
                                _ => 0,
                            }
                        }
                        Phase::Upload => {
                            let url = speedtest::up_url(&base, fresh());
                            match client.post_bytes(&url, &[], &body, "application/octet-stream", ASK_TIMEOUT) {
                                Ok(r) if (200..300).contains(&r.status) => ASK_BYTES,
                                _ => 0,
                            }
                        }
                        Phase::Ping => 0,
                    };
                    if moved == 0 {
                        // A failed ask: wait a breath rather than hammering.
                        std::thread::sleep(Duration::from_millis(100));
                        continue;
                    }
                    all.fetch_add(moved, Ordering::Relaxed);
                    let now = Instant::now();
                    if now >= warmup_end {
                        counted.fetch_add(moved, Ordering::Relaxed);
                    }
                    // About four reports a second per phase (whoever is
                    // first past the gap reports for everyone).
                    let gap = now.duration_since(started).as_millis() as u64;
                    let last = last_report.load(Ordering::Relaxed);
                    if gap >= last + REPORT_EVERY.as_millis() as u64
                        && last_report
                            .compare_exchange(last, gap, Ordering::Relaxed, Ordering::Relaxed)
                            .is_ok()
                    {
                        let secs = (now - warmup_end.max(started)).as_secs_f64();
                        let live = if now >= warmup_end {
                            speedtest::mbps(counted.load(Ordering::Relaxed), secs.max(0.001))
                        } else {
                            0.0
                        };
                        let frac = ((now - started).as_secs_f64() / speedtest::PHASE_SECS).clamp(0.0, 1.0) as f32;
                        Shared::send(
                            &sink,
                            SpeedtestEvent::Phase { phase: kind, live_mbps: live, frac, ping_ms: 0.0, jitter_ms: 0.0 },
                        );
                    }
                }
            });
        }
    });

    let counted_secs = speedtest::PHASE_SECS - speedtest::WARMUP_SECS;
    PhaseResult {
        mbps: speedtest::mbps(counted.load(Ordering::Relaxed), counted_secs),
        all_bytes: all.load(Ordering::Relaxed),
        cancelled: shared.cancelled(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    // The Mac app builds this file too; its `EventSink` takes no window handle.
    #[cfg(windows)]
    fn sink(tx: mpsc::Sender<AppEvent>) -> EventSink {
        EventSink::new(tx, crate::events::SendHwnd(0))
    }

    #[cfg(not(windows))]
    fn sink(tx: mpsc::Sender<AppEvent>) -> EventSink {
        EventSink::new(tx)
    }

    /// The real worker against the live test server (CI's Windows unit tests
    /// run it with `--ignored`): a test runs start to finish — ping, both
    /// phases, a result with numbers in it. Point `PONI_SPEEDTEST_URL` at a
    /// local server with `__down`, `__up` and `cdn-cgi/trace` to run it
    /// without the network.
    #[test]
    #[ignore = "asks the live test server"]
    fn a_test_runs_to_a_result() {
        let (tx, rx) = mpsc::channel();
        let service = SpeedtestService::start(sink(tx)).expect("the Speedtest thread starts");
        assert!(service.run(), "a test is queued");
        assert!(!service.run(), "not twice at once");
        let start = Instant::now();
        let mut phases = Vec::new();
        let outcome = loop {
            let ev = rx
                .recv_timeout(Duration::from_secs(90))
                .expect("the Speedtest thread never answered");
            match ev {
                AppEvent::Speedtest(SpeedtestEvent::Started) => {}
                AppEvent::Speedtest(SpeedtestEvent::Phase { phase, .. }) => phases.push(phase),
                AppEvent::Speedtest(SpeedtestEvent::Done(o)) => break o,
                AppEvent::Speedtest(other) => panic!("unexpected Speedtest event {other:?} after {phases:?}"),
                _ => panic!("unexpected event after {phases:?}"),
            }
        };
        println!(
            "test in {:.1} s: {:.1} ms ping, {:.1} jitter, {:.2} down, {:.2} up Mbps, colo {}, {} bytes",
            start.elapsed().as_secs_f64(),
            outcome.ping_ms,
            outcome.jitter_ms,
            outcome.download_mbps,
            outcome.upload_mbps,
            outcome.colo,
            outcome.bytes,
        );
        // Download, then upload (each reported several times as it runs).
        let mut seen: Vec<Phase> = Vec::new();
        for p in &phases {
            if seen.last() != Some(p) {
                seen.push(*p);
            }
        }
        assert_eq!(seen, [Phase::Download, Phase::Upload]);
        assert!(outcome.ping_ms > 0.0 && outcome.download_mbps > 0.0 && outcome.upload_mbps > 0.0);
        assert!(outcome.bytes > 0);
    }
}
