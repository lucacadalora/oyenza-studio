//! Internet speed test: the numbers and their maths (`services::speedtest`
//! in the Windows and Mac apps does the asking, only when the person presses
//! Go). Pure and OS-free: URLs, the trace answer, and how samples become
//! ping, jitter and megabits.

// ------------------------------------------------------------------ the ask

/// Where the test runs: Cloudflare's speed-test host (the same endpoints
/// its own speed test uses). `PONI_SPEEDTEST_URL` overrides it in the apps
/// (a local server, for tests).
pub const BASE: &str = "https://speed.cloudflare.com";

/// How many tiny asks make the ping (the median counts, not the mean: one
/// hiccup shouldn't move it).
pub const PINGS: usize = 10;
/// Connections kept busy through each phase.
pub const CONNECTIONS: usize = 4;
/// Seconds per phase (download, then upload). The first
/// [`WARMUP_SECS`] of each phase is thrown away (slow start).
pub const PHASE_SECS: f64 = 8.0;
/// Seconds of each phase that don't count.
pub const WARMUP_SECS: f64 = 2.0;
/// Bytes per ask inside a phase: big enough that a fast line stays busy,
/// small enough that counting them costs nothing.
pub const CHUNK_BYTES: u64 = 1_000_000;

/// A download ask: `bytes` of throwaway data. `run` changes every ask, so
/// no cache anywhere can answer from memory.
pub fn down_url(base: &str, bytes: u64, run: u64) -> String {
    format!("{base}/__down?bytes={bytes}&run={run}")
}

/// An upload ask (the body is the service's to send).
pub fn up_url(base: &str, run: u64) -> String {
    format!("{base}/__up?run={run}")
}

/// The trace ask: who answered, and from where (colo = the airport code).
pub fn trace_url(base: &str) -> String {
    format!("{base}/cdn-cgi/trace")
}

/// `colo` and `ip` out of a trace answer (`colo=SIN`, `ip=203.0.113.7`).
/// Empty strings when the answer doesn't carry them.
pub fn trace_info(body: &str) -> (String, String) {
    let (colo, ip, _) = trace_server(body);
    (colo, ip)
}

/// The whole trace story: `colo`, `ip` and `loc` (the country, "ID").
/// Empty strings when the answer doesn't carry them.
pub fn trace_server(body: &str) -> (String, String, String) {
    let (mut colo, mut ip, mut loc) = (String::new(), String::new(), String::new());
    for line in body.lines() {
        if let Some(v) = line.strip_prefix("colo=") {
            colo = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("ip=") {
            ip = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("loc=") {
            loc = v.trim().to_string();
        }
    }
    (colo, ip, loc)
}

// --------------------------------------------------------------- the maths

/// Ping and jitter from samples in milliseconds: the median ping, and the
/// mean jump between one sample and the next. None without samples.
pub fn ping_stats(samples_ms: &[f64]) -> Option<(f64, f64)> {
    ping_detail(samples_ms).map(|d| (d.median_ms, d.jitter_ms))
}

/// The full ping story from samples: median (the headline), jitter, and the
/// spread around it (min, mean, max). None without usable samples.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PingDetail {
    pub median_ms: f64,
    pub jitter_ms: f64,
    pub min_ms: f64,
    pub avg_ms: f64,
    pub max_ms: f64,
}

pub fn ping_detail(samples_ms: &[f64]) -> Option<PingDetail> {
    let valid: Vec<f64> = samples_ms.iter().copied().filter(|v| v.is_finite() && *v >= 0.0).collect();
    if valid.is_empty() {
        return None;
    }
    let mut sorted = valid.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = sorted.len();
    let median_ms = if n % 2 == 1 { sorted[n / 2] } else { (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0 };
    let jitter_ms = if valid.len() < 2 {
        0.0
    } else {
        let jumps: f64 = valid.windows(2).map(|w| (w[1] - w[0]).abs()).sum();
        jumps / (valid.len() - 1) as f64
    };
    Some(PingDetail {
        median_ms,
        jitter_ms,
        min_ms: sorted[0],
        avg_ms: valid.iter().sum::<f64>() / valid.len() as f64,
        max_ms: sorted[n - 1],
    })
}

/// How a ping feels: the word the page puts beside the number.
pub fn ping_word(ms: f64) -> &'static str {
    if ms < 20.0 {
        "Excellent"
    } else if ms < 50.0 {
        "Good"
    } else if ms < 100.0 {
        "Fair"
    } else {
        "Poor"
    }
}

/// What this connection is good for, in one line — download speed first,
/// upload and ping holding the top tier back (a fast line with a laggy
/// ping is no gaming line).
pub fn verdict(download_mbps: f64, upload_mbps: f64, ping_ms: f64) -> &'static str {
    if download_mbps >= 100.0 && upload_mbps >= 20.0 && ping_ms < 50.0 {
        "Great for 4K streaming, calls & gaming"
    } else if download_mbps >= 25.0 && upload_mbps >= 5.0 {
        "Good for HD streaming & video calls"
    } else if download_mbps >= 10.0 && upload_mbps >= 2.0 {
        "Fine for web, music & HD calls"
    } else if download_mbps >= 3.0 {
        "Fine for web, mail & messages"
    } else {
        "Just the basics: web & messages"
    }
}

/// Megabits per second for `bytes` moved in `secs` (0 when `secs` say
/// nothing).
pub fn mbps(bytes: u64, secs: f64) -> f64 {
    if secs <= 0.0 || !secs.is_finite() {
        return 0.0;
    }
    bytes as f64 * 8.0 / secs / 1_000_000.0
}

/// "940", "86.4", "1.23" — the decimals a speed needs, no more.
pub fn fmt_mbps(v: f64) -> String {
    if !v.is_finite() || v <= 0.0 {
        return "0.00".into();
    }
    if v >= 100.0 {
        format!("{}", v.round() as u64)
    } else if v >= 10.0 {
        format!("{v:.1}")
    } else {
        format!("{v:.2}")
    }
}

/// "12 ms", or "0.4 ms" for a loopback-fast answer.
pub fn fmt_ms(v: f64) -> String {
    if !v.is_finite() || v < 0.0 {
        return "— ms".into();
    }
    if v >= 10.0 {
        format!("{} ms", v.round() as u64)
    } else {
        format!("{v:.1} ms")
    }
}

/// One finished test, as the page shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outcome {
    pub ping_ms: f64,
    pub jitter_ms: f64,
    /// The ping spread: fastest, mean and slowest sample.
    pub ping_min_ms: f64,
    pub ping_avg_ms: f64,
    pub ping_max_ms: f64,
    /// Ping asks sent and lost (sent = answered + lost).
    pub pings_sent: u32,
    pub pings_lost: u32,
    pub download_mbps: f64,
    pub upload_mbps: f64,
    /// Bytes moved downloading and uploading (warmup included).
    pub download_bytes: u64,
    pub upload_bytes: u64,
    /// The whole test, seconds.
    pub duration_secs: f64,
    /// When it finished (Unix seconds; 0 = unknown).
    pub at_unix: i64,
    /// The answering server's airport code ("SIN"), when it said.
    pub colo: String,
    /// The country the server saw ("ID"), when it said.
    pub loc: String,
    /// The public IP the server saw, when it said.
    pub ip: String,
    /// Bytes moved both ways, all asks together.
    pub bytes: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ping_is_the_median_and_jitter_the_mean_jump() {
        // One slow sample doesn't move the median; jitter averages the jumps.
        let (ping, jitter) = ping_stats(&[10.0, 12.0, 11.0, 90.0, 13.0]).unwrap();
        assert_eq!(ping, 12.0);
        assert!((jitter - (2.0 + 1.0 + 79.0 + 77.0) / 4.0).abs() < 1e-9);
        // Even count: the middle two averaged.
        let (ping, _) = ping_stats(&[10.0, 20.0]).unwrap();
        assert_eq!(ping, 15.0);
        // One sample: no jumps, no jitter. None: nothing to say.
        assert_eq!(ping_stats(&[7.5]), Some((7.5, 0.0)));
        assert_eq!(ping_stats(&[]), None);
    }

    #[test]
    fn mbps_counts_bits_over_the_counted_seconds() {
        assert_eq!(mbps(12_500_000, 1.0), 100.0);
        assert_eq!(mbps(12_500_000, 2.0), 50.0);
        assert_eq!(mbps(1_000_000, 0.0), 0.0);
        assert_eq!(mbps(0, 8.0), 0.0);
    }

    #[test]
    fn trace_carries_the_colo_and_the_ip() {
        let (colo, ip) = trace_info("fl=1\nip=203.0.113.7\ncolo=SIN\nhttp=http/1.1\n");
        assert_eq!((colo.as_str(), ip.as_str()), ("SIN", "203.0.113.7"));
        assert_eq!(trace_info("nothing=relevant"), (String::new(), String::new()));
    }

    #[test]
    fn asks_carry_their_size_and_a_fresh_run() {
        assert_eq!(down_url(BASE, 250_000, 42), "https://speed.cloudflare.com/__down?bytes=250000&run=42");
        assert_eq!(up_url("http://127.0.0.1:9", 7), "http://127.0.0.1:9/__up?run=7");
        assert_eq!(trace_url(BASE), "https://speed.cloudflare.com/cdn-cgi/trace");
    }

    #[test]
    fn ping_detail_carries_min_avg_and_max_beside_the_median() {
        let d = ping_detail(&[10.0, 12.0, 11.0, 90.0, 13.0]).unwrap();
        assert_eq!(d.median_ms, 12.0);
        assert_eq!(d.min_ms, 10.0);
        assert_eq!(d.max_ms, 90.0);
        assert!((d.avg_ms - 27.2).abs() < 1e-9);
        assert!(ping_detail(&[]).is_none());
    }

    #[test]
    fn trace_server_also_carries_the_country() {
        let (colo, ip, loc) = trace_server("fl=1\nloc=ID\nip=203.0.113.7\ncolo=JOG\n");
        assert_eq!((colo.as_str(), ip.as_str(), loc.as_str()), ("JOG", "203.0.113.7", "ID"));
    }

    #[test]
    fn verdict_says_what_the_speed_is_good_for() {
        assert_eq!(ping_word(12.0), "Excellent");
        assert_eq!(ping_word(40.0), "Good");
        assert_eq!(ping_word(80.0), "Fair");
        assert_eq!(ping_word(250.0), "Poor");
        assert!(verdict(400.0, 80.0, 15.0).contains("4K"));
        assert!(verdict(40.0, 10.0, 30.0).contains("HD"));
        assert!(verdict(2.0, 1.0, 120.0).contains("web"));
        // A fast line with a laggy ping is not a gaming line.
        assert!(!verdict(400.0, 80.0, 250.0).contains("4K & gaming"));
    }

    #[test]
    fn numbers_print_only_the_decimals_they_need() {
        assert_eq!(fmt_mbps(940.4), "940");
        assert_eq!(fmt_mbps(86.44), "86.4");
        assert_eq!(fmt_mbps(1.234), "1.23");
        assert_eq!(fmt_mbps(0.0), "0.00");
        assert_eq!(fmt_ms(12.4), "12 ms");
        assert_eq!(fmt_ms(0.44), "0.4 ms");
    }
}
