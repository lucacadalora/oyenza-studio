//! live-proof HOST PORT tls|plain FILE.pcm   (16 kHz mono s16le, played at real speed)
//! Keys: SNX_KEYS, comma separated, one for each stream it may open.

mod live;
mod ws;

use live::{Got, Live};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use ws::Socket;

const STEP_MS: u64 = 40;
const MAX_STREAMS: usize = 8;
/// A live service answers all the time, silence too: nothing for this long is a dead line.
const QUIET: Duration = Duration::from_secs(10);

enum In {
    Audio(Vec<i16>),
    AudioEnd,
    Message(usize, String),
    Dead(usize, String),
}

fn bytes(pcm: &[i16]) -> Vec<u8> {
    pcm.iter().flat_map(|s| s.to_le_bytes()).collect()
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 5 {
        eprintln!("live-proof HOST PORT tls|plain FILE.pcm");
        std::process::exit(2);
    }
    let (host, port, tls) = (a[1].clone(), a[2].parse::<u16>().expect("port"), a[3] == "tls");
    let keys: Vec<String> = std::env::var("SNX_KEYS").unwrap_or_default().split(',').filter(|s| !s.is_empty()).map(Into::into).collect();
    let pcm: Vec<i16> = std::fs::read(&a[4]).expect("file").chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
    let secs = pcm.len() as f64 / live::RATE as f64;

    let (tx, rx) = mpsc::channel::<In>();
    let feed = tx.clone();
    let t0 = Instant::now();
    std::thread::spawn(move || {
        let step = live::RATE * STEP_MS as usize / 1000;
        for (i, c) in pcm.chunks(step).enumerate() {
            let due = Duration::from_millis((i as u64 + 1) * STEP_MS);
            std::thread::sleep(due.saturating_sub(t0.elapsed()));
            if feed.send(In::Audio(c.to_vec())).is_err() {
                return;
            }
        }
        let _ = feed.send(In::AudioEnd);
    });

    let mut l = Live::default();
    let (mut stream, mut sock, mut ended, mut asked_end) = (0usize, None::<Socket>, false, false);
    let (mut first, mut late, mut seen, mut slow_send) = (None, Vec::<f64>::new(), 0u64, 0f64);
    let mut connects = Vec::new();
    let mut again = Vec::new();
    let mut cut_at = std::env::var("DROP_AT").ok().and_then(|s| s.parse::<f64>().ok());
    let mut last_msg = Instant::now();
    let mut gap = 0f64;
    let outcome = loop {
        if sock.is_none() {
            if stream >= MAX_STREAMS || stream >= keys.len() {
                break "gave up".to_string();
            }
            let c0 = Instant::now();
            stream += 1;
            match Socket::connect(&host, port, tls, "/transcribe-websocket", &keys[stream - 1]) {
                Ok(s) => {
                    connects.push(c0.elapsed().as_millis());
                    asked_end = false;
                    last_msg = Instant::now();
                    let (r, out, me) = (s.clone(), tx.clone(), stream);
                    std::thread::spawn(move || loop {
                        match r.receive() {
                            Ok(Some(m)) => { if out.send(In::Message(me, m)).is_err() { return } }
                            Ok(None) => { let _ = out.send(In::Dead(me, "closed".into())); return }
                            Err(e) => { let _ = out.send(In::Dead(me, e)); return }
                        }
                    });
                    // Read first, then speak: a refusal may come before the first send ends.
                    let sent = s.text(&live::start_message()).and_then(|()| again.chunks(live::RATE / 5).try_for_each(|c| s.binary(&bytes(c))));
                    if let Err(e) = sent { eprintln!("stream {stream}: {e}") }
                    sock = Some(s);
                }
                Err(e) => {
                    eprintln!("stream {stream}: {e}");
                    std::thread::sleep(Duration::from_millis(500));
                    continue;
                }
            }
        }
        if ended && !asked_end {
            asked_end = true;
            if let Some(s) = &sock { let _ = s.text(""); }
        }
        let mut dead = None;
        if cut_at.is_some_and(|c| t0.elapsed().as_secs_f64() > c) {
            cut_at = None;
            if let Some(s) = &sock { s.close() }
        }
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(In::Audio(p)) => {
                l.heard(&p);
                let c0 = Instant::now();
                if let Err(e) = sock.as_ref().unwrap().binary(&bytes(&p)) { dead = Some(e) }
                slow_send = slow_send.max(c0.elapsed().as_secs_f64());
            }
            Ok(In::AudioEnd) => ended = true,
            Ok(In::Message(me, m)) if me == stream => { gap = gap.max(last_msg.elapsed().as_secs_f64()); last_msg = Instant::now(); match l.take(&m) {
                Got::Words { fresh, finished } => {
                    let now = t0.elapsed().as_secs_f64();
                    for w in &fresh {
                        if first.is_none() { first = Some(now) }
                        if w.end > seen { seen = w.end; late.push(now - w.end as f64 / 1000.0) }
                    }
                    if finished { break "finished".to_string() }
                }
                Got::Error { code, kind } => break format!("refused {code} {kind}"),
                Got::Unreadable => {}
            } },
            Ok(In::Dead(me, e)) if me == stream => dead = Some(e),
            Ok(_) => {}
            Err(_) => {}
        }
        if dead.is_none() && last_msg.elapsed() > QUIET { dead = Some(format!("quiet for {} s", QUIET.as_secs())) }
        if let Some(e) = dead {
            eprintln!("stream {stream} dropped at {:.1} s: {e}", t0.elapsed().as_secs_f64());
            // Its last word may still be on the way: why it closed.
            let until = Instant::now() + Duration::from_millis(300);
            let mut why = None;
            while why.is_none() {
                match rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
                    Ok(In::Audio(p)) => l.heard(&p),
                    Ok(In::AudioEnd) => ended = true,
                    Ok(In::Message(me, m)) if me == stream => if let Got::Error { code, kind } = l.take(&m) { why = Some(format!("refused {code} {kind}")) },
                    Ok(In::Dead(me, _)) if me == stream => break,
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
            if let Some(s) = sock.take() { s.close() }
            if let Some(w) = why { break w }
            again = l.again();
        }
    };
    if let Some(s) = &sock { s.close() }
    late.sort_by(f64::total_cmp);
    let pick = |q: f64| late.get(((late.len() as f64 - 1.0).max(0.0) * q) as usize).copied().unwrap_or(-1.0);
    println!("outcome        {outcome}");
    println!("audio          {secs:.1} s, wall {:.1} s, streams {stream}, connect ms {connects:?}", t0.elapsed().as_secs_f64());
    println!("first word at  {:.2} s", first.unwrap_or(-1.0));
    println!("word delay     median {:.2} s, p90 {:.2} s, worst {:.2} s ({} words)", pick(0.5), pick(0.9), pick(1.0), late.len());
    println!("slowest send   {:.3} s, longest quiet {gap:.1} s, audio lost {} ms, final words {}", slow_send, l.lost_ms, l.done.len());
    println!("--\n{}", l.text());
    std::process::exit(if outcome == "finished" { 0 } else { 1 });
}
