//! Speedtest page (the Speedtest add-on): ping, jitter and download and
//! upload speeds against the test server, on demand only. Pressing Go
//! starts one test through `services::speedtest`; nothing runs while the
//! page is closed, and leaving the page (or switching the add-on off)
//! stops a test under way. The last result (and this run's earlier ones,
//! for the tiles' "vs last run") stays in memory (`AppState::speedtest`).
//!
//! Laid out like the System page: a progress ring with the live number
//! and the phase stepper on the left, and on the right the phase curves
//! in a chart box, the four numbers as dotted tiles, then the detail,
//! the verdict and where it all ran. Colours follow System's network
//! module: downloads blue, uploads green here so the two curves read
//! apart at a glance (ping cyan, jitter purple).

use crate::commands::{Command, SpeedtestCmd};
use crate::gfx::{TextStyle, Weight};
use crate::services::speedtest::Phase;
use crate::state::AppState;
use crate::ui::{wid, PillStyle, Ui, PILL_SMALL};
use poni_core::datetime::{civil_from_days, fmt_clock, LocalDateTime};
use poni_core::geom::{palette, Color, Point, Rect};
use poni_core::phonedrop::fmt_bytes;
use poni_core::speedtest::{fmt_mbps, fmt_ms, ping_word, verdict};
use poni_core::svgpath::Seg;

const HEIGHT: f32 = 208.0;
/// The gauge column on the left, and the gap (the divider sits in it).
const LEFT_W: f32 = 176.0;
const COL_GAP: f32 = 24.0;
const RING_R: f32 = 46.0;
const RING_CY: f32 = 62.0;
/// The chart box and the tiles under it.
const CHART_H: f32 = 58.0;
const TILE_H: f32 = 52.0;
const TILE_GAP: f32 = 8.0;
/// Phase colours: ping, download, upload (the stepper, ring, dots).
const PING_C: Color = palette::CYAN;
const DOWN_C: Color = palette::BLUE;
const UP_C: Color = palette::GREEN;
const JITTER_C: Color = palette::PURPLE;
const BOX_C: Color = Color::white(0.06);
const GRID_C: Color = Color::white(0.07);
const RULE_C: Color = Color::white(0.10);
const TRACK_C: Color = Color::white(0.12);

pub fn height(_st: &AppState) -> f32 {
    HEIGHT
}

pub fn draw(ui: &mut Ui, st: &mut AppState, area: Rect) {
    let area = Rect::new(area.x, area.y, area.w, HEIGHT);
    let s = &st.speedtest;
    let (running, phase, live_mbps, phase_frac, live_ping, live_jitter, error) =
        (s.running, s.phase, s.live_mbps, s.phase_frac, s.live_ping_ms, s.live_jitter_ms, s.error.clone());
    let outcome = s.outcome.clone();
    let past = s.past.first().cloned();
    let down_live = s.down_live.clone();
    let up_live = s.up_live.clone();

    draw_gauge(ui, st, area, running, phase, live_mbps, phase_frac, live_ping, &outcome);
    // The divider between the gauge and the numbers.
    let div_x = area.x + LEFT_W + COL_GAP / 2.0;
    ui.c.line(Point::new(div_x, area.y + 10.0), Point::new(div_x, area.y + HEIGHT - 14.0), RULE_C, 1.0);
    draw_numbers(ui, st, area, running, phase, live_ping, live_jitter, &down_live, &up_live, &outcome, &past, &error);
}

/// The left column: the progress ring around the live (or last download)
/// number, the phase caption and stepper under it, and Go/Cancel.
#[allow(clippy::too_many_arguments)]
fn draw_gauge(
    ui: &mut Ui,
    st: &mut AppState,
    area: Rect,
    running: bool,
    phase: Phase,
    live_mbps: f64,
    phase_frac: f32,
    live_ping: f64,
    outcome: &Option<poni_core::speedtest::Outcome>,
) {
    let cx = area.x + LEFT_W / 2.0;
    let centre = Point::new(cx, area.y + RING_CY);
    // Ring progress: the running phase's share, full for a finished
    // test, empty before the first. Its colour is the phase's.
    let (progress, ring_c): (f32, Color) = if running {
        let c = match phase {
            Phase::Ping => PING_C,
            Phase::Download => DOWN_C,
            Phase::Upload => UP_C,
        };
        (phase_frac.clamp(0.0, 1.0), c)
    } else if outcome.is_some() {
        (1.0, DOWN_C)
    } else {
        (0.0, DOWN_C)
    };
    ui.c.ring(centre, RING_R, 6.5, progress, TRACK_C, ring_c);

    // The number in the ring: live ping while pinging, the live speed in
    // a phase, else the last download.
    let (big, unit, caption): (String, &str, String) = if running {
        match phase {
            Phase::Ping => (
                if live_ping > 0.0 { fmt_ms(live_ping).trim_end_matches(" ms").to_string() } else { "…".into() },
                "ms",
                "Pinging…".into(),
            ),
            Phase::Download => (fmt_mbps(live_mbps), "Mbps", "Downloading…".into()),
            Phase::Upload => (fmt_mbps(live_mbps), "Mbps", "Uploading…".into()),
        }
    } else if let Some(o) = outcome {
        (fmt_mbps(o.download_mbps), "Mbps", "Download".into())
    } else {
        ("—".into(), "Mbps", "Not tested yet".into())
    };
    let big_st = TextStyle::display().tabular().top();
    let (bw, bh) = ui.c.measure(&big, &big_st, LEFT_W);
    ui.c.text(
        &big,
        Rect::new(cx - bw / 2.0, centre.y - bh / 2.0 - 7.0, bw + 2.0, bh),
        &big_st,
    );
    let unit_st = TextStyle::caption().color(palette::TEXT_DIM).top();
    let (uw, uh) = ui.c.measure(unit, &unit_st, 60.0);
    ui.c.text(unit, Rect::new(cx - uw / 2.0, centre.y + bh / 2.0 - 4.0, uw + 2.0, uh), &unit_st);
    let cap_st = TextStyle::footnote().color(palette::TEXT_DIM);
    let (cw, _) = ui.c.measure(&caption, &cap_st, LEFT_W);
    ui.c.text(&caption, Rect::new(cx - cw / 2.0, centre.y + RING_R + 8.0, cw + 2.0, 16.0), &cap_st);

    // The stepper: ping, download, upload — done phases full, the
    // running one filling, the rest track.
    let steps: [(Phase, &str, Color); 3] =
        [(Phase::Ping, "Ping", PING_C), (Phase::Download, "Down", DOWN_C), (Phase::Upload, "Up", UP_C)];
    let seg_w = (LEFT_W - 24.0 - 2.0 * 6.0) / 3.0;
    let seg_y = centre.y + RING_R + 34.0;
    let order = |p: Phase| match p {
        Phase::Ping => 0,
        Phase::Download => 1,
        Phase::Upload => 2,
    };
    for (i, (p, label, c)) in steps.iter().enumerate() {
        let x = area.x + 12.0 + i as f32 * (seg_w + 6.0);
        let done = !running && outcome.is_some();
        let fill = if done {
            1.0
        } else if running && order(*p) < order(phase) {
            1.0
        } else if running && *p == phase {
            phase_frac.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let r = Rect::new(x, seg_y, seg_w, 5.0);
        ui.c.fill_rrect(r, 2.5, TRACK_C);
        if fill > 0.0 {
            ui.c.fill_rrect(Rect::new(x, seg_y, seg_w * fill, 5.0), 2.5, *c);
        }
        let lab_st = TextStyle::caption().color(if fill > 0.0 { *c } else { palette::TEXT_FAINT });
        let (lw, _) = ui.c.measure(label, &lab_st, seg_w);
        ui.c.text(label, Rect::new(x + (seg_w - lw) / 2.0, seg_y + 8.0, lw + 2.0, 13.0), &lab_st);
    }

    // Go / Cancel, under the stepper.
    let label = if running { "Cancel" } else if outcome.is_some() { "Test again" } else { "Go" };
    let w = ui.pill_width(label, false, true).min(LEFT_W);
    let btn = Rect::new(cx - w / 2.0, seg_y + 38.0, w, PILL_SMALL);
    if ui.pill(wid("speedtest.go"), btn, label, None, PillStyle::Primary(palette::BLUE)).clicked {
        st.cmd(Command::Speedtest(if running { SpeedtestCmd::Cancel } else { SpeedtestCmd::Start }));
    }
    if running {
        // Live speeds arrive several times a second; keep drawing while
        // they do (and stop the moment the test ends).
        ui.request_anim();
    }
}

/// The right column: the curve chart, the four tiles, then the detail,
/// verdict and footer lines.
#[allow(clippy::too_many_arguments)]
fn draw_numbers(
    ui: &mut Ui,
    st: &AppState,
    area: Rect,
    running: bool,
    phase: Phase,
    live_ping: f64,
    live_jitter: f64,
    down_live: &[f32],
    up_live: &[f32],
    outcome: &Option<poni_core::speedtest::Outcome>,
    past: &Option<poni_core::speedtest::Outcome>,
    error: &Option<String>,
) {
    let x = area.x + LEFT_W + COL_GAP;
    let w = (area.right() - x).max(0.0);
    let dim = TextStyle::caption().color(palette::TEXT_DIM);
    let faint = TextStyle::caption().color(palette::TEXT_FAINT);

    // --- the chart -----------------------------------------------------
    let head_y = area.y + 4.0;
    let title = if running {
        match phase {
            Phase::Ping => "PINGING",
            Phase::Download => "DOWNLOADING · LIVE",
            Phase::Upload => "UPLOADING · LIVE",
        }
    } else if outcome.is_some() {
        "DOWNLOAD & UPLOAD"
    } else {
        "SPEED OVER TIME"
    };
    ui.c.text(title, Rect::new(x, head_y, w, 13.0), &dim);
    // Legend at the right of the heading, and the peak beside it.
    let peak = down_live.iter().chain(up_live.iter()).copied().fold(0.0f32, f32::max);
    let legend = [("Down", DOWN_C), ("Up", UP_C)];
    let mut lx = x + w;
    for (name, c) in legend.iter().rev() {
        let (nw, _) = ui.c.measure(name, &dim, 60.0);
        lx -= nw + 2.0;
        ui.c.text(name, Rect::new(lx, head_y, nw + 2.0, 13.0), &dim);
        lx -= 10.0;
        ui.c.fill_circle(Point::new(lx + 3.0, head_y + 6.0), 3.0, *c);
        lx -= 6.0;
    }
    if peak > 0.0 {
        let p = format!("peak {}", fmt_mbps(peak as f64));
        let (pw, _) = ui.c.measure(&p, &faint, 120.0);
        ui.c.text(&p, Rect::new(lx - pw - 10.0, head_y, pw + 2.0, 13.0), &faint);
    }

    let chart = Rect::new(x, head_y + 16.0, w, CHART_H);
    ui.c.fill_rrect(chart, 6.0, BOX_C);
    for i in 1..4 {
        let gy = (chart.y + chart.h * i as f32 / 4.0).round();
        ui.c.line(Point::new(chart.x + 6.0, gy), Point::new(chart.right() - 6.0, gy), GRID_C, 1.0);
    }
    if peak > 0.0 {
        let top = peak * 1.15;
        plot(ui, down_live, top, DOWN_C, chart);
        plot(ui, up_live, top, UP_C, chart);
    } else {
        let msg = if running && phase == Phase::Ping {
            "Pinging the test server…"
        } else {
            "Press Go to measure your connection"
        };
        let stl = TextStyle::footnote().color(palette::TEXT_FAINT);
        let (mw, mh) = ui.c.measure(msg, &stl, w);
        ui.c.text(msg, Rect::new(chart.x + (w - mw) / 2.0, chart.center().y - mh / 2.0, mw + 2.0, mh), &stl);
    }

    // --- the tiles -----------------------------------------------------
    // Values: live while running, the last outcome at rest.
    let (ping_v, jitter_v, down_v, up_v): (String, String, String, String) = if running {
        let ping = if live_ping > 0.0 { fmt_ms(live_ping) } else { "—".into() };
        let jitter = if live_jitter > 0.0 { fmt_ms(live_jitter) } else { "—".into() };
        let down = if phase == Phase::Download {
            format!("{} Mbps", fmt_mbps(st.speedtest.live_mbps))
        } else if phase == Phase::Upload {
            format!("{} Mbps", fmt_mbps(outcome.as_ref().map_or(0.0, |o| o.download_mbps)))
        } else {
            "—".into()
        };
        let up = if phase == Phase::Upload {
            format!("{} Mbps", fmt_mbps(st.speedtest.live_mbps))
        } else {
            "—".into()
        };
        (ping, jitter, down, up)
    } else if let Some(o) = outcome {
        (
            fmt_ms(o.ping_ms),
            fmt_ms(o.jitter_ms),
            format!("{} Mbps", fmt_mbps(o.download_mbps)),
            format!("{} Mbps", fmt_mbps(o.upload_mbps)),
        )
    } else {
        ("—".into(), "—".into(), "—".into(), "—".into())
    };
    let prev = if running { None } else { past.as_ref() };
    let tiles: [(&str, Color, String, Option<(String, bool)>); 4] = [
        ("Ping", PING_C, ping_v, prev.and_then(|p| outcome.as_ref().and_then(|o| delta(o.ping_ms, p.ping_ms, true)))),
        ("Jitter", JITTER_C, jitter_v, None),
        (
            "Download",
            DOWN_C,
            down_v,
            prev.and_then(|p| outcome.as_ref().and_then(|o| delta(o.download_mbps, p.download_mbps, false))),
        ),
        (
            "Upload",
            UP_C,
            up_v,
            prev.and_then(|p| outcome.as_ref().and_then(|o| delta(o.upload_mbps, p.upload_mbps, false))),
        ),
    ];
    let tile_w = (w - TILE_GAP * 3.0) / 4.0;
    let tiles_y = chart.bottom() + 10.0;
    for (i, (name, dot, value, d)) in tiles.iter().enumerate() {
        let tx = x + i as f32 * (tile_w + TILE_GAP);
        let r = Rect::new(tx, tiles_y, tile_w, TILE_H);
        ui.c.fill_rrect(r, 6.0, BOX_C);
        ui.c.fill_circle(Point::new(tx + 11.0, tiles_y + 13.0), 3.0, *dot);
        ui.c.text(name, Rect::new(tx + 18.0, tiles_y + 6.0, tile_w - 20.0, 13.0), &dim);
        let val_st = TextStyle::body().weight(Weight::Semibold).tabular();
        ui.c.text(value, Rect::new(tx + 10.0, tiles_y + 21.0, tile_w - 14.0, 17.0), &val_st);
        if let Some((d, good)) = d {
            let c = if d.trim_start_matches(['+', '-']).starts_with('0') || d.starts_with("0%") { palette::TEXT_FAINT } else if *good { palette::GREEN } else { palette::RED };
            let d_st = TextStyle::caption().tabular().color(c);
            ui.c.text(d, Rect::new(tx + 10.0, tiles_y + 39.0, tile_w - 14.0, 12.0), &d_st);
        }
    }

    // --- detail, verdict, footer ---------------------------------------
    let mut y = tiles_y + TILE_H + 8.0;
    let line_st = TextStyle::footnote().color(palette::TEXT_DIM);
    if let Some(err) = error {
        ui.c.text(err, Rect::new(x, y, w, 15.0), &line_st.color(palette::RED));
    } else {
        let detail = if running {
            match phase {
                Phase::Ping => "10 tiny asks to the nearest test server…".to_string(),
                Phase::Download => "Downloading throwaway data…".to_string(),
                Phase::Upload => "Uploading throwaway data…".to_string(),
            }
        } else if let Some(o) = outcome {
            format!(
                "Ping {}–{} · avg {} · {} lost of {}",
                fmt_ms(o.ping_min_ms),
                fmt_ms(o.ping_max_ms),
                fmt_ms(o.ping_avg_ms),
                o.pings_lost,
                o.pings_sent
            )
        } else {
            "On demand only — nothing runs until you press Go".to_string()
        };
        ui.c.text(&detail, Rect::new(x, y, w, 15.0), &line_st);
    }
    y += 18.0;
    if !running {
        if let Some(o) = outcome {
            let (word, c) = ping_word_color(o.ping_ms);
            ui.c.fill_circle(Point::new(x + 3.5, y + 7.0), 3.0, c);
            let text = format!("{} ping · {}", word, verdict(o.download_mbps, o.upload_mbps, o.ping_ms));
            ui.c.text(&text, Rect::new(x + 12.0, y, w - 12.0, 15.0), &line_st);
        } else if error.is_none() {
            ui.c.text("About 25–100 MB per test, depending on your speeds", Rect::new(x, y, w, 15.0), &faint);
        }
    } else if error.is_none() {
        let text = match phase {
            Phase::Ping => "Measuring latency and jitter…",
            Phase::Download => "Measuring download speed…",
            Phase::Upload => "Measuring upload speed…",
        };
        ui.c.text(text, Rect::new(x + 12.0, y, w - 12.0, 15.0), &line_st);
        ui.c.fill_circle(Point::new(x + 3.5, y + 7.0), 3.0, match phase {
            Phase::Ping => PING_C,
            Phase::Download => DOWN_C,
            Phase::Upload => UP_C,
        });
    }
    y += 18.0;
    // The footer: where it ran, what it moved, when.
    let foot_st = TextStyle::caption().color(palette::TEXT_FAINT);
    let foot = if let Some(o) = outcome {
        if running {
            String::new()
        } else {
            let mut bits: Vec<String> = Vec::new();
            let mut via = String::new();
            if !o.colo.is_empty() {
                via = o.colo.clone();
            }
            if !o.loc.is_empty() {
                if !via.is_empty() {
                    via.push_str(" (");
                    via.push_str(&o.loc);
                    via.push(')');
                } else {
                    via = o.loc.clone();
                }
            }
            if !via.is_empty() {
                bits.push(format!("via {via}"));
            }
            if !o.ip.is_empty() {
                bits.push(o.ip.clone());
            }
            bits.push(format!("{} moved", fmt_bytes(o.bytes)));
            if o.at_unix > 0 {
                if let Some(t) = local_at(st, o.at_unix) {
                    bits.push(fmt_clock(&t, st.settings.use_24h));
                }
            }
            if o.duration_secs > 0.0 {
                bits.push(format!("{} s", o.duration_secs.round() as u64));
            }
            bits.join(" · ")
        }
    } else {
        String::new()
    };
    if !foot.is_empty() {
        ui.c.text(&foot, Rect::new(x, y, w, 14.0), &foot_st);
    }
}

/// One phase curve rising from the chart's baseline, each series spanning
/// the box (download and upload are sequential phases over the same
/// seconds, so overlaying them compares their shapes fairly).
fn plot(ui: &mut Ui, s: &[f32], top: f32, color: Color, r: Rect) {
    if s.is_empty() || top <= 0.0 || r.w < 2.0 || r.h < 2.0 {
        return;
    }
    let inset = 8.0;
    let x_of = |i: usize| if s.len() == 1 { r.x + inset } else { r.x + inset + (r.w - 2.0 * inset) * i as f32 / (s.len() - 1) as f32 };
    let y_of = |v: f32| r.bottom() - 5.0 - (v / top).clamp(0.0, 1.0) * (r.h - 10.0);
    if s.len() == 1 {
        ui.c.fill_circle(Point::new(x_of(0), y_of(s[0])), 2.0, color);
        return;
    }
    let line: Vec<Seg> = s
        .iter()
        .enumerate()
        .map(|(i, v)| if i == 0 { Seg::MoveTo(x_of(i), y_of(*v)) } else { Seg::LineTo(x_of(i), y_of(*v)) })
        .collect();
    let mut area = line.clone();
    area.push(Seg::LineTo(x_of(s.len() - 1), r.bottom() - 2.0));
    area.push(Seg::LineTo(x_of(0), r.bottom() - 2.0));
    area.push(Seg::Close);
    ui.c.path(&area, Some(color.mul_alpha(0.18)), None);
    ui.c.path(&line, None, Some((color, 1.5)));
}

/// "+9% vs last" / "−3% vs last" (the minus is a plain hyphen: the fonts
/// here draw it reliably). `lower_better` for ping. None without a
/// previous reading to compare against.
fn delta(cur: f64, prev: f64, lower_better: bool) -> Option<(String, bool)> {
    if prev <= 0.0 || cur < 0.0 {
        return None;
    }
    let pct = ((cur - prev) / prev * 100.0).round() as i64;
    let good = if lower_better { pct <= 0 } else { pct >= 0 };
    let signed = if pct > 0 { format!("+{pct}%") } else { format!("{pct}%") };
    Some((format!("{signed} vs last"), good))
}

fn ping_word_color(ms: f64) -> (&'static str, Color) {
    match ping_word(ms) {
        "Excellent" => ("Excellent", palette::GREEN),
        "Good" => ("Good", palette::CYAN),
        "Fair" => ("Fair", palette::YELLOW),
        _ => ("Poor", palette::RED),
    }
}

/// The local time for a finished test's Unix seconds, by the same offset
/// the app state already carries.
fn local_at(st: &AppState, unix: i64) -> Option<LocalDateTime> {
    let offset_min = poni_core::oyenza::offset_minutes(&st.local, st.unix) as i64;
    let local_secs = unix + offset_min * 60;
    let days = local_secs.div_euclid(86_400);
    let tod = local_secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    Some(LocalDateTime { year, month: month as u8, day: day as u8, hour: (tod / 3600) as u8, minute: ((tod % 3600) / 60) as u8, second: (tod % 60) as u8 })
}
