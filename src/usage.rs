//! `thermic usage`: quota / rate-limit usage of the AI agents installed on this machine.
//!
//! Each provider is shown only when its CLI is installed, and queried only with the
//! credentials that CLI already stored (macOS Keychain, or its own file on Linux).
//! Tokens go to the provider's own API and nowhere else, and never on a command
//! line (curl reads its headers from stdin). Expired sign-ins are reported, not
//! refreshed: refreshing would rotate tokens owned by the agent's CLI.

use serde_json::Value;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

struct Meter {
    label: String,
    /// Percent used, 0..=100. None with `unlimited`.
    used: Option<f64>,
    unlimited: bool,
    detail: String,
    /// Unix seconds.
    resets: Option<i64>,
}

struct Report {
    name: &'static str,
    plan: String,
    meters: Vec<Meter>,
    error: Option<String>,
}

impl Report {
    fn new(name: &'static str) -> Report {
        Report { name, plan: String::new(), meters: vec![], error: None }
    }
    fn fail(mut self, e: impl Into<String>) -> Report {
        self.error = Some(e.into());
        self
    }
}

struct Provider {
    installed: fn() -> bool,
    fetch: fn() -> Report,
}

const PROVIDERS: &[Provider] = &[
    Provider { installed: || has_bin("claude") || home(".claude").is_dir(), fetch: claude },
    Provider { installed: || has_bin("copilot") || home(".copilot").is_dir(), fetch: copilot },
];

// ---------------------------------------------------------------- providers

fn claude() -> Report {
    let r = Report::new("Claude Code");
    let raw = keychain("Claude Code-credentials").or_else(|| std::fs::read_to_string(home(".claude/.credentials.json")).ok());
    let Some(creds) = raw.and_then(|s| serde_json::from_str::<Value>(&s).ok()) else {
        return r.fail("not signed in (run `claude`, then /login)");
    };
    let o = &creds["claudeAiOauth"];
    let Some(token) = o["accessToken"].as_str() else {
        return r.fail("signed in with an API key: no subscription limits to show");
    };
    let mut r = r;
    r.plan = o["subscriptionType"].as_str().map(title_case).unwrap_or_default();
    if o["expiresAt"].as_i64().is_some_and(|ms| ms / 1000 < now()) {
        return r.fail("sign-in expired; open Claude Code to refresh it");
    }
    let auth = format!("Bearer {token}");
    let headers = [("Authorization", auth.as_str()), ("anthropic-beta", "oauth-2025-04-20")];
    let v = match get_json("https://api.anthropic.com/api/oauth/usage", &headers) {
        Ok(v) => v,
        Err(e) => return r.fail(e),
    };
    for (key, label) in [
        ("five_hour", "Session (5h)"),
        ("seven_day", "Weekly"),
        ("seven_day_opus", "Weekly · Opus"),
        ("seven_day_sonnet", "Weekly · Sonnet"),
        ("seven_day_oauth_apps", "Weekly · apps"),
    ] {
        let w = &v[key];
        if let Some(u) = w["utilization"].as_f64() {
            r.meters.push(Meter {
                label: label.into(),
                used: Some(u),
                unlimited: false,
                detail: String::new(),
                resets: w["resets_at"].as_str().and_then(parse_time),
            });
        }
    }
    let x = &v["extra_usage"];
    if x["is_enabled"].as_bool() == Some(true) {
        let scale = 10f64.powi(x["decimal_places"].as_i64().unwrap_or(0) as i32);
        let cur = x["currency"].as_str().unwrap_or("");
        let detail = match (x["used_credits"].as_f64(), x["monthly_limit"].as_f64()) {
            (Some(u), Some(l)) => format!("{:.2} / {:.2} {cur}", u / scale, l / scale),
            _ => String::new(),
        };
        r.meters.push(Meter {
            label: "Extra usage".into(),
            used: x["utilization"].as_f64(),
            unlimited: false,
            detail,
            resets: None,
        });
    }
    if r.meters.is_empty() {
        return r.fail("no usage limits reported for this account");
    }
    r
}

fn copilot() -> Report {
    let r = Report::new("GitHub Copilot");
    let token = ["COPILOT_GITHUB_TOKEN", "GH_TOKEN", "GITHUB_TOKEN"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|t| !t.is_empty()))
        .or_else(|| keychain("copilot-cli"));
    let Some(token) = token else {
        return r.fail("not signed in (run `copilot`, then /login)");
    };
    let auth = format!("token {token}");
    let headers = [("Authorization", auth.as_str()), ("Accept", "application/json")];
    let v = match get_json("https://api.github.com/copilot_internal/user", &headers) {
        Ok(v) => v,
        Err(e) => return r.fail(e),
    };
    let mut r = r;
    let plan = v["copilot_plan"].as_str().map(title_case).unwrap_or_default();
    r.plan = match v["login"].as_str() {
        Some(l) if !plan.is_empty() => format!("{plan} · {l}"),
        Some(l) => l.into(),
        None => plan,
    };
    let resets = v["quota_reset_date_utc"].as_str().or(v["quota_reset_date"].as_str()).and_then(parse_time);
    let Some(snaps) = v["quota_snapshots"].as_object() else {
        return r.fail("no quota information for this account");
    };
    let order = |k: &str| match k {
        "premium_interactions" => 0,
        "chat" => 1,
        "completions" => 2,
        _ => 3,
    };
    let mut keys: Vec<&String> = snaps.keys().collect();
    keys.sort_by_key(|k| (order(k), k.to_string()));
    for k in keys {
        let q = &snaps[k];
        let label = match k.as_str() {
            "premium_interactions" => "Premium requests".to_string(),
            other => title_case(&other.replace('_', " ")),
        };
        if q["unlimited"].as_bool() == Some(true) {
            r.meters.push(Meter { label, used: None, unlimited: true, detail: String::new(), resets: None });
            continue;
        }
        let total = q["entitlement"].as_f64().unwrap_or(0.0);
        let left = q["quota_remaining"].as_f64().or(q["remaining"].as_f64()).unwrap_or(0.0);
        let used = q["percent_remaining"].as_f64().map(|p| 100.0 - p);
        let detail = if total > 0.0 {
            format!("{} / {}", thousands((total - left).max(0.0).round() as i64), thousands(total.round() as i64))
        } else {
            String::new()
        };
        r.meters.push(Meter { label, used, unlimited: false, detail, resets });
    }
    r
}

// ---------------------------------------------------------------- plumbing

fn home(rel: &str) -> PathBuf {
    dirs::home_dir().unwrap_or_default().join(rel)
}

fn has_bin(name: &str) -> bool {
    let path = std::env::var("PATH").unwrap_or_default();
    // The server may run with launchd's bare PATH: also look where agent CLIs usually live.
    let extra = [home(".local/bin"), "/opt/homebrew/bin".into(), "/usr/local/bin".into(), home(".npm-global/bin")];
    std::env::split_paths(&path).chain(extra).any(|d| d.join(name).is_file())
}

/// A generic password from the login Keychain (macOS only).
fn keychain(service: &str) -> Option<String> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let out = Command::new("security")
        .args(["find-generic-password", "-s", service, "-w"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let s = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (out.status.success() && !s.is_empty()).then_some(s)
}

/// GET `url` with curl; headers travel through stdin so tokens never show up in `ps`.
fn get_json(url: &str, headers: &[(&str, &str)]) -> Result<Value, String> {
    let q = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let mut cfg = format!("url = \"{}\"\n", q(url));
    for (k, v) in headers {
        cfg += &format!("header = \"{}: {}\"\n", q(k), q(v));
    }
    cfg += &format!("header = \"User-Agent: thermic/{}\"\n", env!("CARGO_PKG_VERSION"));
    let mut child = Command::new("curl")
        .args(["-sS", "-m", "10", "-w", "\n%{http_code}", "-K", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("curl: {e}"))?;
    child.stdin.take().unwrap().write_all(cfg.as_bytes()).map_err(|e| e.to_string())?;
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stdout);
    let (body, code) = text.rsplit_once('\n').unwrap_or(("", &text));
    match code.trim() {
        "200" => serde_json::from_str(body).map_err(|_| "unexpected response".to_string()),
        "401" | "403" => Err("not authorized; sign in again with the agent's CLI".into()),
        "429" => Err("rate limited; try again in a minute".into()),
        "000" | "" => Err("network error".into()),
        c => Err(format!("HTTP {c}")),
    }
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Days since 1970-01-01 for a proleptic Gregorian date.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// RFC 3339 (`2026-12-01T22:19:59.89+00:00`, `...Z`) or a bare date, to Unix seconds.
fn parse_time(s: &str) -> Option<i64> {
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let days = days_from_civil(n(0..4)?, n(5..7)?, n(8..10)?);
    if s.len() < 19 {
        return Some(days * 86400);
    }
    let secs = days * 86400 + n(11..13)? * 3600 + n(14..16)? * 60 + n(17..19)?;
    let tz = s[19..].trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let off = match tz.as_bytes().first() {
        Some(b'+') | Some(b'-') if tz.len() >= 6 => {
            let sign = if tz.starts_with('-') { -1 } else { 1 };
            sign * (tz[1..3].parse::<i64>().ok()? * 3600 + tz[4..6].parse::<i64>().ok()? * 60)
        }
        _ => 0,
    };
    Some(secs - off)
}

fn fmt_in(secs: i64) -> String {
    let (d, h, m) = (secs / 86400, secs % 86400 / 3600, secs % 3600 / 60);
    match () {
        _ if secs <= 0 => "now".into(),
        _ if d >= 3 => format!("in {d}d"),
        _ if d > 0 => format!("in {d}d {h}h"),
        _ if h > 0 => format!("in {h}h {m}m"),
        _ => format!("in {}m", m.max(1)),
    }
}

fn title_case(s: &str) -> String {
    s.split(' ')
        .map(|w| {
            let mut c = w.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect::<String>()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn thousands(n: i64) -> String {
    let s = n.abs().to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    if n < 0 { format!("-{out}") } else { out }
}

fn term_width() -> usize {
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    let ok = unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) } == 0;
    if ok && ws.ws_col > 0 { ws.ws_col as usize } else { 80 }
}

fn fetch_all() -> Vec<Report> {
    std::thread::scope(|s| {
        let jobs: Vec<_> = PROVIDERS.iter().filter(|p| (p.installed)()).map(|p| s.spawn(p.fetch)).collect();
        jobs.into_iter().filter_map(|j| j.join().ok()).collect()
    })
}

// ---------------------------------------------------------------- output

struct Style {
    on: bool,
}

impl Style {
    fn paint(&self, code: &str, s: &str) -> String {
        if self.on { format!("\x1b[{code}m{s}\x1b[0m") } else { s.to_string() }
    }
}

fn render(reports: &[Report], width: usize, st: &Style, footer: &str) -> String {
    const LABEL: usize = 17;
    let mut out = String::new();
    let line = |out: &mut String, s: String| {
        out.push_str(&s);
        out.push_str("\r\n");
    };
    line(&mut out, String::new());
    if reports.is_empty() {
        line(&mut out, format!("  {}", st.paint("2", "No supported agents found (Claude Code, GitHub Copilot CLI).")));
    }
    // label, bar, " 100%", "  " + detail/reset
    let bar_w = width.saturating_sub(2 + LABEL + 1 + 6 + 30).clamp(8, 32);
    for r in reports {
        let head = st.paint("1", r.name);
        let plan = if r.plan.is_empty() { String::new() } else { format!("  {}", st.paint("2", &r.plan)) };
        line(&mut out, format!("  {head}{plan}"));
        if let Some(e) = &r.error {
            line(&mut out, format!("    {}", st.paint("33", e)));
        }
        for m in &r.meters {
            let label = format!("{:<LABEL$}", m.label);
            if m.unlimited {
                line(&mut out, format!("  {label} {}", st.paint("2", "unlimited")));
                continue;
            }
            let pct = m.used.unwrap_or(0.0).clamp(0.0, 100.0);
            let color = if pct >= 90.0 { "31" } else if pct >= 70.0 { "33" } else { "32" };
            let fill = ((pct / 100.0) * bar_w as f64).round() as usize;
            let bar = format!("{}{}", st.paint(color, &"█".repeat(fill)), st.paint("2", &"░".repeat(bar_w - fill)));
            let num = if pct > 0.0 && pct < 10.0 && pct.fract() != 0.0 { format!("{pct:.1}%") } else { format!("{pct:.0}%") };
            let mut tail = vec![];
            if !m.detail.is_empty() {
                tail.push(m.detail.clone());
            }
            if let Some(t) = m.resets {
                tail.push(format!("resets {}", fmt_in(t - now())));
            }
            let tail = if tail.is_empty() { String::new() } else { format!("  {}", st.paint("2", &tail.join(" · "))) };
            line(&mut out, format!("  {label} {bar} {}{tail}", st.paint(color, &format!("{num:>5}"))));
        }
        line(&mut out, String::new());
    }
    if !footer.is_empty() {
        line(&mut out, format!("  {}", st.paint("2", footer)));
    }
    out
}

fn local_hhmm() -> String {
    let t = now() as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&t, &mut tm) };
    format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)
}

/// Raw-ish stdin (no line buffering or echo) for single-key commands; restored on drop.
struct RawStdin(Option<libc::termios>);

impl RawStdin {
    fn new() -> RawStdin {
        unsafe {
            let mut t: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(libc::STDIN_FILENO, &mut t) != 0 {
                return RawStdin(None);
            }
            let old = t;
            t.c_lflag &= !(libc::ICANON | libc::ECHO);
            t.c_cc[libc::VMIN] = 0;
            t.c_cc[libc::VTIME] = 0;
            libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &t);
            RawStdin(Some(old))
        }
    }

    /// A key byte within `timeout`, if any.
    fn key(&self, timeout: Duration) -> Option<u8> {
        let mut fd = libc::pollfd { fd: libc::STDIN_FILENO, events: libc::POLLIN, revents: 0 };
        if unsafe { libc::poll(&mut fd, 1, timeout.as_millis() as i32) } <= 0 {
            return None;
        }
        let mut b = [0u8; 16];
        let n = std::io::stdin().read(&mut b).ok()?;
        (n > 0).then(|| b[0])
    }
}

impl Drop for RawStdin {
    fn drop(&mut self) {
        if let Some(t) = self.0 {
            unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &t) };
        }
        print!("\x1b[?25h");
        let _ = std::io::stdout().flush();
    }
}

/// Print usage once, or (`watch`) keep it on screen, refreshing every `every` until q / Esc.
pub fn run(watch: bool, every: Duration) -> anyhow::Result<()> {
    let tty = unsafe { libc::isatty(libc::STDOUT_FILENO) } == 1;
    let st = Style { on: tty };
    if !watch {
        print!("{}", render(&fetch_all(), term_width(), &st, "").replace("\r\n", "\n"));
        return Ok(());
    }
    let raw = RawStdin::new();
    let mut out = std::io::stdout();
    let show = |out: &mut std::io::Stdout, body: &str| {
        let _ = write!(out, "\x1b[?25l\x1b[H\x1b[2J{body}");
        let _ = out.flush();
    };
    loop {
        show(&mut out, &format!("\r\n  {}\r\n", st.paint("2", "checking usage…")));
        let reports = fetch_all();
        let footer = format!("updated {} · r refresh · q close", local_hhmm());
        let mut width = term_width();
        show(&mut out, &render(&reports, width, &st, &footer));
        let until = Instant::now() + every;
        let refresh = loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break true;
            }
            match raw.key(left.min(Duration::from_millis(250))) {
                Some(b'q') | Some(0x1b) | Some(0x03) => return Ok(()),
                Some(b'r') => break true,
                _ => {}
            }
            // The popup is resized after it starts: redraw at the new width.
            if term_width() != width {
                width = term_width();
                show(&mut out, &render(&reports, width, &st, &footer));
            }
        };
        if !refresh {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_times() {
        assert_eq!(parse_time("1970-01-02"), Some(86400));
        assert_eq!(parse_time("2026-12-01T22:19:59.896205+00:00"), Some(1796163599));
        assert_eq!(parse_time("2026-12-01T22:19:59Z"), Some(1796163599));
        assert_eq!(parse_time("2026-12-01T17:19:59-05:00"), Some(1796163599));
    }

    #[test]
    fn formats() {
        assert_eq!(thousands(50000), "50,000");
        assert_eq!(thousands(343), "343");
        assert_eq!(fmt_in(4 * 3600 + 52 * 60), "in 4h 52m");
        assert_eq!(fmt_in(2 * 86400 + 3600), "in 2d 1h");
        assert_eq!(fmt_in(31 * 86400), "in 31d");
        assert_eq!(title_case("premium interactions"), "Premium Interactions");
    }
}
