//! TV temperature and processor warnings (#67). While the setting is on, a worker reads the TV's
//! chip temperature and processor load every few seconds: from Glasshouse's API where it runs on
//! the TV (`/api/stats` on its port 8080; a request from the TV itself needs no token), else from
//! the files Glasshouse reads them from (`/proc/lg/pm/temperature`, or the kernel's thermal zone,
//! and `/proc/stat`). Over a limit, a small warning is drawn over everything, the video included.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

static ON: AtomicBool = AtomicBool::new(false);
static TEMP_LIMIT: AtomicU32 = AtomicU32::new(85);
static CPU_LIMIT: AtomicU32 = AtomicU32::new(95);
static STARTED: AtomicBool = AtomicBool::new(false);
static LAST: Mutex<Option<Reading>> = Mutex::new(None);
/// Readings in a row with the processor at or over its limit.
static CPU_OVER: AtomicU32 = AtomicU32::new(0);

const POLL: Duration = Duration::from_secs(5);
/// How long Glasshouse is left alone after it did not answer.
const GLASSHOUSE_RETRY: Duration = Duration::from_secs(60);
/// The processor warns only after this many readings in a row over its limit (a short burst,
/// like a video starting, is not worth one). The temperature changes slowly: it warns at once.
const CPU_READINGS: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    /// The chip's temperature in °C (None: the TV has no sensor the app can read).
    pub temp: Option<u32>,
    /// The processor's load in percent.
    pub cpu: Option<u32>,
    /// Glasshouse's figures (else read by the app).
    pub glasshouse: bool,
}

/// The settings, every frame (the host's tick).
pub fn configure(on: bool, temp_limit: u32, cpu_limit: u32) {
    TEMP_LIMIT.store(temp_limit, Ordering::Relaxed);
    CPU_LIMIT.store(cpu_limit, Ordering::Relaxed);
    let was = ON.swap(on, Ordering::Relaxed);
    if on && !was {
        // A fresh start: no stale figures from before it was switched off.
        *LAST.lock().unwrap() = None;
        CPU_OVER.store(0, Ordering::Relaxed);
    }
    if on && !STARTED.swap(true, Ordering::Relaxed) {
        let _ = std::thread::Builder::new().name("tvhealth".into()).spawn(worker);
    }
}

/// The latest reading, while the setting is on.
pub fn reading() -> Option<Reading> {
    if !ON.load(Ordering::Relaxed) {
        return None;
    }
    *LAST.lock().unwrap()
}

/// What is over its limit now, as the warning shows it ("86 °C", "CPU 97%"), or None.
pub fn warning() -> Option<String> {
    let r = reading()?;
    warning_for(&r, TEMP_LIMIT.load(Ordering::Relaxed), CPU_LIMIT.load(Ordering::Relaxed), CPU_OVER.load(Ordering::Relaxed))
}

fn warning_for(r: &Reading, temp_limit: u32, cpu_limit: u32, cpu_over: u32) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(t) = r.temp.filter(|t| *t >= temp_limit) {
        parts.push(format!("{t} °C"));
    }
    if let Some(c) = r.cpu.filter(|c| *c >= cpu_limit && cpu_over >= CPU_READINGS) {
        parts.push(format!("{} {c}%", crate::i18n::tr("CPU")));
    }
    (!parts.is_empty()).then(|| parts.join("  "))
}

/// The reading as the settings show it: "34 °C · CPU 42% · Glasshouse".
pub fn reading_text() -> String {
    match reading() {
        None => crate::i18n::tr("Checking\u{2026}").into(),
        Some(r) => reading_line(&r),
    }
}

fn reading_line(r: &Reading) -> String {
    let mut parts = Vec::new();
    if let Some(t) = r.temp {
        parts.push(format!("{t} °C"));
    }
    if let Some(c) = r.cpu {
        parts.push(format!("{} {c}%", crate::i18n::tr("CPU")));
    }
    if parts.is_empty() {
        return crate::i18n::tr("Not available").into();
    }
    parts.push((if r.glasshouse { "Glasshouse" } else { "ytnative" }).into());
    parts.join(" \u{00B7} ")
}

fn worker() {
    let mut own = Own::default();
    let mut glasshouse_after: Option<Instant> = None;
    let mut logged = None;
    loop {
        if !ON.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_secs(1));
            continue;
        }
        let gh = if glasshouse_after.is_none_or(|t| Instant::now() >= t) { glasshouse() } else { None };
        if gh.is_none() && glasshouse_after.is_none_or(|t| Instant::now() >= t) {
            glasshouse_after = Some(Instant::now() + GLASSHOUSE_RETRY);
        }
        if gh.is_some() {
            glasshouse_after = None;
        }
        // The app's own CPU figure needs two samples: it keeps sampling while Glasshouse answers.
        let mine = own.read();
        let r = gh.unwrap_or(mine);
        if logged != Some(r.glasshouse) {
            logged = Some(r.glasshouse);
            crate::log(&format!(
                "tvhealth: figures from {} (temperature {})",
                if r.glasshouse { "Glasshouse" } else { "the app" },
                if r.temp.is_some() { "read" } else { "not available" }
            ));
        }
        let over = r.cpu.is_some_and(|c| c >= CPU_LIMIT.load(Ordering::Relaxed));
        let n = if over { CPU_OVER.load(Ordering::Relaxed).saturating_add(1) } else { 0 };
        CPU_OVER.store(n, Ordering::Relaxed);
        let before = std::mem::replace(&mut *LAST.lock().unwrap(), Some(r));
        // A frame for a changed figure (the settings show it) or while a warning is up (it moves
        // a little over time, against burn-in).
        if before != Some(r) || warning().is_some() {
            plx_machine::present::wake_from_worker();
        }
        std::thread::sleep(POLL);
    }
}

/// Glasshouse's figures, if it answers on this TV.
fn glasshouse() -> Option<Reading> {
    use std::io::{Read, Write};
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], 8080));
    let mut s = std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(300)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    s.set_write_timeout(Some(Duration::from_secs(1))).ok()?;
    s.write_all(b"GET /api/stats HTTP/1.0\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").ok()?;
    let mut buf = Vec::new();
    s.take(4 << 20).read_to_end(&mut buf).ok()?;
    parse_glasshouse(&buf)
}

fn parse_glasshouse(resp: &[u8]) -> Option<Reading> {
    let split = resp.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&resp[..split]).ok()?;
    if !head.lines().next()?.contains(" 200") {
        return None;
    }
    let v: serde_json::Value = serde_json::from_slice(&resp[split + 4..]).ok()?;
    // Glasshouse's answer, not another server's on the same port.
    v.get("tvwebVersion")?;
    let num = |k: &str| v[k].as_f64().filter(|n| *n > 0.0 || k == "load").map(|n| n.round() as u32);
    Some(Reading { temp: num("temp"), cpu: num("load").map(|c| c.min(100)), glasshouse: true })
}

/// The app's own reading: the temperature from LG's file (whole degrees) or the kernel's thermal
/// zone (millidegrees), and the processor's load from `/proc/stat` between two readings.
#[derive(Default)]
struct Own {
    prev: Option<(u64, u64)>,
}

impl Own {
    fn read(&mut self) -> Reading {
        let temp = std::fs::read_to_string("/proc/lg/pm/temperature")
            .ok()
            .and_then(|t| t.trim().parse::<u32>().ok())
            .or_else(|| {
                std::fs::read_to_string("/sys/class/thermal/thermal_zone0/temp").ok().and_then(|t| t.trim().parse::<u32>().ok()).map(|m| (m + 500) / 1000)
            })
            .filter(|t| *t > 0);
        let now = std::fs::read_to_string("/proc/stat").ok().and_then(|s| cpu_times(&s));
        let cpu = match (self.prev, now) {
            (Some(a), Some(b)) => load_between(a, b),
            _ => None,
        };
        if now.is_some() {
            self.prev = now;
        }
        Reading { temp, cpu, glasshouse: false }
    }
}

/// (busy, total) jiffies from `/proc/stat`'s first line (every core together). Idle and iowait
/// count as idle.
fn cpu_times(stat: &str) -> Option<(u64, u64)> {
    let line = stat.lines().find(|l| l.starts_with("cpu "))?;
    let f: Vec<u64> = line.split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
    if f.len() < 4 {
        return None;
    }
    // Guest time is already counted in user time.
    let total: u64 = f.iter().take(8).sum();
    let idle = f[3] + f.get(4).copied().unwrap_or(0);
    Some((total - idle, total))
}

fn load_between(a: (u64, u64), b: (u64, u64)) -> Option<u32> {
    let total = b.1.checked_sub(a.1).filter(|t| *t > 0)?;
    let busy = b.0.saturating_sub(a.0).min(total);
    Some(((busy * 100 + total / 2) / total) as u32)
}

/// The warning, drawn last on every frame while something is over its limit: a flame and the
/// figure, top right. It moves a few pixels every minute so it never sits still on an OLED.
pub fn draw() {
    let Some(text) = warning() else { return };
    use crate::ui;
    use plx_ui::Rect;
    let p = plx_ui::Painter::root();
    let minute = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 60).unwrap_or(0);
    let dx = ((minute * 7) % 5) as f32 * 6.0;
    let dy = ((minute * 3) % 5) as f32 * 6.0;
    let w = 64.0 + 16.0 * text.chars().count() as f32;
    let r = Rect::new(1920.0 - 72.0 - w - dx, 48.0 + dy, w, 56.0);
    ui::fill(p, r, 28.0, [0.0, 0.0, 0.0, 0.6]);
    let orange = [1.0, 0.55, 0.15, 0.9];
    ui::icon::draw(p, ui::icon::Kind::Flame, Rect::new(r.x + 14.0, r.y + 12.0, 32.0, 32.0), orange, false);
    ui::text(p, &text, r.x + 54.0, r.y + 12.0, 28, orange, ui::ALIGN_LEFT, true);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glasshouse_answer() {
        let resp = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"ok\":true,\"tvwebVersion\":\"0.168.0\",\"temp\":34,\"load\":42}";
        assert_eq!(parse_glasshouse(resp), Some(Reading { temp: Some(34), cpu: Some(42), glasshouse: true }));
        // No sensor: Glasshouse sends null.
        let resp = b"HTTP/1.1 200 OK\r\n\r\n{\"tvwebVersion\":\"1\",\"temp\":null,\"load\":0}";
        assert_eq!(parse_glasshouse(resp), Some(Reading { temp: None, cpu: Some(0), glasshouse: true }));
        // Another server on the port, or a refusal.
        assert_eq!(parse_glasshouse(b"HTTP/1.1 200 OK\r\n\r\n{\"temp\":34}"), None);
        assert_eq!(parse_glasshouse(b"HTTP/1.1 401 Unauthorized\r\n\r\n{\"tvwebVersion\":\"1\"}"), None);
    }

    #[test]
    fn processor_load() {
        let a = cpu_times("cpu  100 0 100 800 0 0 0 0 0 0\ncpu0 1 2 3 4\n").unwrap();
        let b = cpu_times("cpu  200 0 200 900 0 0 0 0 0 0\n").unwrap();
        assert_eq!(a, (200, 1000));
        assert_eq!(load_between(a, b), Some(67));
        assert_eq!(load_between(a, a), None);
    }

    #[test]
    fn warns_over_the_limits() {
        let r = Reading { temp: Some(86), cpu: Some(97), glasshouse: true };
        assert_eq!(warning_for(&r, 85, 95, 3).as_deref(), Some("86 °C  CPU 97%"));
        // The processor only after a few readings in a row.
        assert_eq!(warning_for(&r, 85, 95, 1).as_deref(), Some("86 °C"));
        assert_eq!(warning_for(&r, 90, 98, 9), None);
        assert_eq!(reading_line(&r), "86 °C \u{00B7} CPU 97% \u{00B7} Glasshouse");
        assert_eq!(reading_line(&Reading { temp: None, cpu: None, glasshouse: false }), "Not available");
    }
}
