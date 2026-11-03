// Plan quota per AI coding tool: answers "how much have I used, how much is left".
//
// Every tool exposes this differently, so each one has its own reader:
//   claude       `claude -p /usage`, answered locally with no model call. Prose only: neither
//                `--json-schema` nor arguments change it, so the lines are matched strictly.
//   antigravity  `agy -p /usage --output-format json`, also with no model call.
//   codex        The newest `rate_limits` record in the rollout transcripts. It only moves
//                while Codex runs, so the record's age is reported with it.
//   grok         Not readable outside the TUI's `/usage`, reported as such.

use chrono::{DateTime, Datelike, Local, NaiveDateTime, TimeDelta, TimeZone, Utc};
use colored::{ColoredString, Colorize};
use serde::Serialize;
use serde_json::Value;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};
use walkdir::WalkDir;

const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);

const GROK_UNAVAILABLE: &str = "only shown by /usage inside the grok TUI";

/// One quota window of one tool.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Limit {
    /// Models sharing this window, for tools that split their quota (Antigravity).
    pub group: Option<String>,
    pub name: String,
    pub used_percent: f64,
    pub resets_at: Option<DateTime<Utc>>,
    /// Claude's own wording, kept as well because `resets_at` is empty for any wording
    /// `parse_claude_reset` does not recognize.
    pub resets_text: Option<String>,
}

/// What one tool reported. `error` says why `limits` is empty.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ToolUsage {
    pub tool: &'static str,
    /// When the numbers were written down, for a source that is not read live (Codex).
    pub recorded_at: Option<DateTime<Utc>>,
    pub limits: Vec<Limit>,
    pub error: Option<String>,
}

impl ToolUsage {
    fn from_result(tool: &'static str, result: Result<Vec<Limit>, String>) -> Self {
        let (limits, error) = match result {
            Ok(limits) => (limits, None),
            Err(error) => (Vec::new(), Some(error)),
        };
        ToolUsage {
            tool,
            recorded_at: None,
            limits,
            error,
        }
    }
}

pub fn run_usage(json: bool) -> io::Result<()> {
    let usages = collect_usages();
    if json {
        println!("{}", serde_json::to_string_pretty(&usages)?);
    } else {
        print!("{}", render_text(&usages, Utc::now()));
    }
    Ok(())
}

fn collect_usages() -> Vec<ToolUsage> {
    // Each one takes a while on its own; there is no reason to wait for them in turn.
    std::thread::scope(|s| {
        let claude = s.spawn(read_claude);
        let codex = s.spawn(read_codex);
        let antigravity = s.spawn(read_antigravity);
        vec![
            claude.join().expect("claude reader panicked"),
            codex.join().expect("codex reader panicked"),
            antigravity.join().expect("antigravity reader panicked"),
            ToolUsage::from_result("grok", Err(GROK_UNAVAILABLE.to_string())),
        ]
    })
}

fn read_claude() -> ToolUsage {
    // Hooks off: otherwise each read would show up in the session monitor as a session.
    // No MCP servers: connecting to them is most of the startup time, and /usage needs none.
    let result = run_tool(
        "claude",
        &[
            "-p",
            "/usage",
            "--no-session-persistence",
            "--output-format",
            "json",
            "--settings",
            r#"{"disableAllHooks":true}"#,
            "--strict-mcp-config",
        ],
    )
    .and_then(|stdout| parse_claude_usage(&stdout, Utc::now()));
    ToolUsage::from_result("claude", result)
}

fn read_antigravity() -> ToolUsage {
    let result = run_tool("agy", &["-p", "/usage", "--output-format", "json"])
        .and_then(|stdout| parse_agy_usage(&stdout));
    ToolUsage::from_result("antigravity", result)
}

fn read_codex() -> ToolUsage {
    let tool = "codex";
    let record = dirs::home_dir()
        .map(|home| home.join(".codex"))
        .and_then(|codex| {
            latest_codex_record(&[codex.join("sessions"), codex.join("archived_sessions")])
        });
    match record {
        Some(record) => ToolUsage {
            tool,
            recorded_at: Some(record.recorded_at),
            limits: record.limits,
            error: None,
        },
        None => ToolUsage::from_result(tool, Err("no rate limits recorded yet".to_string())),
    }
}

/// Run a tool from a neutral directory, so a project's own settings stay out of the answer.
/// Stdout is returned whatever the exit status: the parsers read the failure from it.
fn run_tool(program: &str, args: &[&str]) -> Result<String, String> {
    let mut child = Command::new(program)
        .args(args)
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => "not installed".to_string(),
            _ => format!("could not run {program}: {e}"),
        })?;

    let mut stdout = child.stdout.take().expect("stdout was piped");
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        stdout.read_to_string(&mut text).map(|_| text)
    });

    let deadline = Instant::now() + COMMAND_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("timed out after {}s", COMMAND_TIMEOUT.as_secs()));
            }
            Err(e) => return Err(format!("could not wait for {program}: {e}")),
        }
    }
    reader
        .join()
        .map_err(|_| format!("could not read {program}'s output"))?
        .map_err(|e| format!("could not read {program}'s output: {e}"))
}

fn parse_claude_usage(stdout: &str, now: DateTime<Utc>) -> Result<Vec<Limit>, String> {
    let wrapper: Value =
        serde_json::from_str(stdout).map_err(|_| "unexpected output from claude".to_string())?;
    let text = wrapper["result"].as_str().unwrap_or_default();
    if wrapper["is_error"].as_bool() != Some(false) {
        return Err(first_line_or(text, "claude reported an error"));
    }
    let limits: Vec<Limit> = text
        .lines()
        .filter_map(|line| parse_claude_line(line, now))
        .collect();
    if limits.is_empty() {
        // An API-key login, or a wording this parser no longer recognizes.
        return Err(first_line_or(text, "no usage in claude's /usage output"));
    }
    Ok(limits)
}

/// `Current week (all models): 3% used · resets Nov 10 at 11am (Asia/Tokyo)`
fn parse_claude_line(line: &str, now: DateTime<Utc>) -> Option<Limit> {
    let (name, rest) = line.split_once(": ")?;
    let (percent, rest) = rest.split_once("% used")?;
    let resets_text = match rest.trim() {
        "" => None,
        tail => Some(tail.strip_prefix("· resets ")?.to_string()),
    };
    Some(Limit {
        group: None,
        name: name.to_string(),
        used_percent: percent.parse().ok()?,
        resets_at: resets_text
            .as_deref()
            .and_then(|text| parse_claude_reset(text, now)),
        resets_text,
    })
}

/// `Nov 10 at 11am (Asia/Tokyo)` or `Nov 4 at 1:10pm (Asia/Tokyo)`, in the machine's zone.
///
/// There is no year, so it is the first one that does not put the reset well in the past:
/// in December, `Jan 2` means next year.
fn parse_claude_reset(text: &str, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let (when, _zone) = text.rsplit_once(" (")?;
    let (date, time) = when.split_once(" at ")?;
    let (clock, meridiem) = time.split_at_checked(time.len().checked_sub(2)?)?;
    // chrono refuses a time with no minutes.
    let minutes = if clock.contains(':') { "" } else { ":00" };
    [now.year(), now.year() + 1].into_iter().find_map(|year| {
        let stamp = format!("{year} {date} {clock}{minutes}{meridiem}");
        let naive = NaiveDateTime::parse_from_str(&stamp, "%Y %b %d %I:%M%P").ok()?;
        let at = Local.from_local_datetime(&naive).single()?.to_utc();
        (at > now - TimeDelta::days(1)).then_some(at)
    })
}

fn first_line_or(text: &str, fallback: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or(fallback)
        .to_string()
}

fn parse_agy_usage(stdout: &str) -> Result<Vec<Limit>, String> {
    let root: Value =
        serde_json::from_str(stdout).map_err(|_| "unexpected output from agy".to_string())?;
    if root["status"].as_str() != Some("SUCCESS") {
        let response = root["response"].as_str().unwrap_or_default();
        return Err(first_line_or(response, "agy reported an error"));
    }
    let groups = root["command"]["data"]["groups"]
        .as_array()
        .ok_or_else(|| "no quota groups in agy's /usage output".to_string())?;

    let mut limits = Vec::new();
    for group in groups {
        let buckets = group["buckets"].as_array().map_or(&[][..], Vec::as_slice);
        for bucket in buckets {
            // Assumed from proto3 JSON, which drops zero values: no fraction means nothing
            // is left. A false alarm beats hiding the one bucket that has run out.
            let remaining = bucket["remaining_fraction"].as_f64().unwrap_or(0.0);
            limits.push(Limit {
                group: group["name"].as_str().map(str::to_string),
                name: bucket["window"].as_str().unwrap_or("unknown").to_string(),
                used_percent: (1.0 - remaining) * 100.0,
                resets_at: bucket["reset_time"]
                    .as_str()
                    .and_then(|t| t.parse::<DateTime<Utc>>().ok()),
                resets_text: None,
            });
        }
    }
    Ok(limits)
}

#[derive(Debug, Clone, PartialEq)]
struct CodexRecord {
    recorded_at: DateTime<Utc>,
    limits: Vec<Limit>,
}

/// The newest record across every rollout under `roots`.
///
/// The newest file is not enough: only some rollouts carry a record at all, and a resumed
/// session writes to an old file without adding one, so a recent mtime can hold an old
/// record. Going newest-first by mtime still lets the walk stop early, since a file last
/// written before the best record cannot hold anything newer.
fn latest_codex_record(roots: &[PathBuf]) -> Option<CodexRecord> {
    let mut files: Vec<(SystemTime, PathBuf)> = roots
        .iter()
        .flat_map(|root| WalkDir::new(root).into_iter().filter_map(Result::ok))
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "jsonl"))
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.into_path())))
        .collect();
    files.sort_by_key(|file| std::cmp::Reverse(file.0));

    let mut best: Option<CodexRecord> = None;
    for (modified, path) in files {
        let is_older = |at: DateTime<Utc>| best.as_ref().is_some_and(|b| at <= b.recorded_at);
        if is_older(modified.into()) {
            break;
        }
        let newer = last_codex_record(&path).filter(|record| !is_older(record.recorded_at));
        if newer.is_some() {
            best = newer;
        }
    }
    best
}

fn last_codex_record(path: &Path) -> Option<CodexRecord> {
    // Unescaped, so this cannot match the same text quoted inside a message or tool output.
    const MARKER: &str = r#""rate_limits":{"#;
    let lines = BufReader::new(File::open(path).ok()?).lines();
    let last = lines
        .map_while(Result::ok)
        .filter(|line| line.contains(MARKER))
        .last()?;
    parse_codex_line(&last)
}

fn parse_codex_line(line: &str) -> Option<CodexRecord> {
    let root: Value = serde_json::from_str(line).ok()?;
    let rate_limits = &root["payload"]["rate_limits"];
    let group = rate_limits["limit_id"]
        .as_str()
        .filter(|id| *id != "codex")
        .map(str::to_string);
    let limits: Vec<Limit> = ["primary", "secondary"]
        .iter()
        .filter_map(|key| parse_codex_window(&rate_limits[*key], group.clone()))
        .collect();
    if limits.is_empty() {
        return None;
    }
    Some(CodexRecord {
        recorded_at: root["timestamp"].as_str()?.parse().ok()?,
        limits,
    })
}

fn parse_codex_window(window: &Value, group: Option<String>) -> Option<Limit> {
    Some(Limit {
        group,
        name: window_name(window["window_minutes"].as_i64()?),
        used_percent: window["used_percent"].as_f64()?,
        resets_at: window["resets_at"]
            .as_i64()
            .and_then(|secs| Utc.timestamp_opt(secs, 0).single()),
        resets_text: None,
    })
}

/// Same names as Antigravity's `window` field, so the rows read alike.
fn window_name(minutes: i64) -> String {
    match minutes {
        10080 => "weekly".to_string(),
        m if m % 60 == 0 => format!("{}h", m / 60),
        m => format!("{m}m"),
    }
}

fn limit_label(limit: &Limit) -> String {
    match &limit.group {
        Some(group) => format!("{group}: {}", limit.name),
        None => limit.name.clone(),
    }
}

fn reset_label(limit: &Limit, now: DateTime<Utc>) -> String {
    match (limit.resets_at, &limit.resets_text) {
        // The figure predates the reset, so it says nothing about the current window.
        (Some(at), _) if at <= now => "window has reset since".to_string(),
        (Some(at), _) => format!(
            "resets in {:>7} ({})",
            format_remaining(at - now),
            at.with_timezone(&Local).format("%b %-d %H:%M")
        ),
        (None, Some(text)) => format!("resets {text}"),
        (None, None) => String::new(),
    }
}

/// Two units are enough to plan around: `6d 23h`, `4h 12m`, `35m`.
fn format_remaining(left: TimeDelta) -> String {
    let (days, hours, minutes) = (
        left.num_days(),
        left.num_hours() % 24,
        left.num_minutes() % 60,
    );
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else {
        format!("{minutes}m")
    }
}

fn shade_used(cell: String, used_percent: f64) -> ColoredString {
    if used_percent >= 90.0 {
        cell.red()
    } else if used_percent >= 70.0 {
        cell.yellow()
    } else {
        cell.normal()
    }
}

fn render_text(usages: &[ToolUsage], now: DateTime<Utc>) -> String {
    let width = usages
        .iter()
        .flat_map(|usage| &usage.limits)
        .map(|limit| limit_label(limit).chars().count())
        .max()
        .unwrap_or(0);

    let mut out = String::new();
    for usage in usages {
        match usage.recorded_at {
            Some(at) => out.push_str(&format!(
                "{}  {}\n",
                usage.tool.bold(),
                format!(
                    "recorded {}",
                    crate::monitor::display::format_relative_time(at)
                )
                .dimmed()
            )),
            None => out.push_str(&format!("{}\n", usage.tool.bold())),
        }
        if let Some(error) = &usage.error {
            out.push_str(&format!("  {}\n", error.dimmed()));
        }
        for limit in &usage.limits {
            let used = shade_used(
                format!("{:>3.0}% used", limit.used_percent),
                limit.used_percent,
            );
            let line = format!(
                "  {:<width$}  {}  {:>3.0}% left  {}",
                limit_label(limit),
                used,
                100.0 - limit.used_percent,
                reset_label(limit, now),
            );
            out.push_str(line.trim_end());
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, FileTimes};
    use tempfile::TempDir;

    fn claude_output(text: &str) -> String {
        serde_json::json!({"is_error": false, "num_turns": 0, "result": text}).to_string()
    }

    fn at(text: &str) -> DateTime<Utc> {
        text.parse().unwrap()
    }

    #[test]
    fn claude_limits_are_read_and_the_advice_below_them_is_not() {
        let text = "You are currently using your subscription to power your Claude Code usage\n\
            \n\
            Current session: 3% used · resets Nov 4 at 1:10pm (Asia/Tokyo)\n\
            Current week (all models): 12.5% used · resets Nov 10 at 11am (Asia/Tokyo)\n\
            Current week (Fable): 0% used\n\
            \n\
            What's contributing to your limits usage?\n\
            Last 24h · 368 requests · 8 sessions\n  \
            70%  Start fresh when you switch tasks · run /clear\n  \
            Top skills: /launch-chrome-debug 5%, /contextual-commit 1%\n";
        let limits = parse_claude_usage(&claude_output(text), at("2026-11-04T00:00:00Z")).unwrap();

        let names: Vec<&str> = limits.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Current session",
                "Current week (all models)",
                "Current week (Fable)"
            ]
        );
        assert_eq!(limits[0].used_percent, 3.0);
        assert_eq!(
            limits[0].resets_text.as_deref(),
            Some("Nov 4 at 1:10pm (Asia/Tokyo)")
        );
        assert_eq!(limits[0].resets_at, Some(local(2026, 11, 4, 13, 10)));
        assert_eq!(limits[1].used_percent, 12.5);
        assert_eq!(limits[1].resets_at, Some(local(2026, 11, 10, 11, 0)));
        assert_eq!(limits[2].resets_text, None);
        assert_eq!(limits[2].resets_at, None);
    }

    fn local(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> DateTime<Utc> {
        Local
            .with_ymd_and_hms(year, month, day, hour, minute, 0)
            .unwrap()
            .to_utc()
    }

    #[test]
    fn a_claude_reset_with_no_year_is_the_next_one_to_come() {
        let parse = |text, now| parse_claude_reset(text, now);
        let december = local(2026, 12, 30, 12, 0);
        assert_eq!(
            parse("Jan 2 at 9am (Asia/Tokyo)", december),
            Some(local(2027, 1, 2, 9, 0))
        );
        // Noticed just after it passed, which must not read as a year away.
        assert_eq!(
            parse("Dec 30 at 11:59am (Asia/Tokyo)", december),
            Some(local(2026, 12, 30, 11, 59))
        );
        assert_eq!(
            parse("Dec 30 at 12am (Asia/Tokyo)", december),
            Some(local(2026, 12, 30, 0, 0))
        );
    }

    #[test]
    fn an_unrecognized_claude_reset_keeps_the_wording_and_has_no_time() {
        let now = at("2026-11-04T00:00:00Z");
        assert_eq!(parse_claude_reset("tomorrow morning", now), None);
        let limit = parse_claude_line("Current session: 3% used · resets soon", now).unwrap();
        assert_eq!(limit.resets_at, None);
        assert_eq!(reset_label(&limit, now), "resets soon");
    }

    #[test]
    fn a_claude_answer_with_no_limit_lines_is_an_error_rather_than_an_empty_list() {
        let err = parse_claude_usage(&claude_output("You are using an API key\n"), Utc::now())
            .unwrap_err();
        assert_eq!(err, "You are using an API key");
    }

    #[test]
    fn a_claude_failure_reports_its_own_message() {
        let stdout = serde_json::json!({"is_error": true, "result": "Not logged in\nRun /login"})
            .to_string();
        assert_eq!(
            parse_claude_usage(&stdout, Utc::now()).unwrap_err(),
            "Not logged in"
        );
        assert!(parse_claude_usage("not json", Utc::now()).is_err());
    }

    #[test]
    fn agy_groups_and_windows_become_limits_with_used_percent() {
        let stdout = serde_json::json!({
            "status": "SUCCESS",
            "command": {"name": "usage", "data": {"groups": [
                {"name": "Gemini Models", "buckets": [
                    {"id": "gemini-weekly", "window": "weekly", "remaining_fraction": 0.75,
                     "reset_time": "2026-11-10T23:24:19Z"},
                    {"id": "gemini-5h", "window": "5h", "reset_time": "2026-11-04T04:24:19Z"}
                ]},
            ]}}
        })
        .to_string();
        let limits = parse_agy_usage(&stdout).unwrap();

        assert_eq!(limits.len(), 2);
        assert_eq!(limits[0].group.as_deref(), Some("Gemini Models"));
        assert_eq!(limits[0].name, "weekly");
        assert_eq!(limits[0].used_percent, 25.0);
        assert_eq!(limits[0].resets_at, Some(at("2026-11-10T23:24:19Z")));
        // A bucket without a fraction must read as used up, not disappear.
        assert_eq!(limits[1].used_percent, 100.0);
    }

    #[test]
    fn an_agy_failure_reports_its_own_message() {
        let stdout =
            serde_json::json!({"status": "ERROR", "response": "not logged in\n"}).to_string();
        assert_eq!(parse_agy_usage(&stdout).unwrap_err(), "not logged in");
    }

    fn codex_line(timestamp: &str, used: f64) -> String {
        serde_json::json!({
            "timestamp": timestamp,
            "payload": {"type": "token_count", "rate_limits": {
                "limit_id": "codex",
                "primary": {"used_percent": used, "window_minutes": 10080, "resets_at": 1793781329},
                "secondary": null,
            }}
        })
        .to_string()
    }

    fn write_rollout(dir: &Path, name: &str, modified: &str, lines: &[String]) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, lines.join("\n") + "\n").unwrap();
        let file = File::options().write(true).open(&path).unwrap();
        file.set_times(FileTimes::new().set_modified(at(modified).into()))
            .unwrap();
        path
    }

    #[test]
    fn a_codex_record_names_its_window_and_skips_the_null_one() {
        let record = parse_codex_line(&codex_line("2026-11-03T22:58:48.098Z", 60.0)).unwrap();
        assert_eq!(record.recorded_at, at("2026-11-03T22:58:48.098Z"));
        assert_eq!(record.limits.len(), 1);
        assert_eq!(record.limits[0].name, "weekly");
        assert_eq!(record.limits[0].group, None);
        assert_eq!(record.limits[0].used_percent, 60.0);
        assert_eq!(
            record.limits[0].resets_at,
            Utc.timestamp_opt(1793781329, 0).single()
        );
    }

    #[test]
    fn the_newest_codex_record_wins_even_from_a_file_that_is_not_the_newest() {
        let dir = TempDir::new().unwrap();
        // Resumed last, so it has the newest mtime, while its record is the oldest.
        write_rollout(
            dir.path(),
            "resumed.jsonl",
            "2026-11-03T23:00:00Z",
            &[codex_line("2026-10-20T10:00:00Z", 1.0)],
        );
        // The newest record, with a later null-limits line that must not hide it.
        write_rollout(
            dir.path(),
            "active.jsonl",
            "2026-11-03T22:00:00Z",
            &[
                codex_line("2026-11-03T21:00:00Z", 60.0),
                r#"{"timestamp":"2026-11-03T21:30:00Z","payload":{"rate_limits":null}}"#
                    .to_string(),
            ],
        );
        // Never reached: written before the best record, and its contents would win if read.
        write_rollout(
            dir.path(),
            "old.jsonl",
            "2026-11-01T00:00:00Z",
            &[codex_line("2026-12-01T00:00:00Z", 99.0)],
        );
        // Newest of all, but no record to offer.
        write_rollout(
            dir.path(),
            "empty.jsonl",
            "2026-11-04T00:00:00Z",
            &[r#"{"payload":{"type":"message"}}"#.to_string()],
        );

        let record = latest_codex_record(&[dir.path().to_path_buf()]).unwrap();
        assert_eq!(record.limits[0].used_percent, 60.0);
        assert_eq!(record.recorded_at, at("2026-11-03T21:00:00Z"));
    }

    #[test]
    fn no_codex_rollouts_means_no_record() {
        let dir = TempDir::new().unwrap();
        assert_eq!(latest_codex_record(&[dir.path().join("missing")]), None);
    }

    #[test]
    fn window_names_match_antigravity_wording() {
        assert_eq!(window_name(10080), "weekly");
        assert_eq!(window_name(300), "5h");
        assert_eq!(window_name(90), "90m");
    }

    fn limit(resets_at: Option<&str>, resets_text: Option<&str>) -> Limit {
        Limit {
            group: None,
            name: "weekly".to_string(),
            used_percent: 60.0,
            resets_at: resets_at.map(at),
            resets_text: resets_text.map(str::to_string),
        }
    }

    #[test]
    fn a_passed_reset_is_called_out_since_the_figure_predates_it() {
        let now = at("2026-11-04T00:00:00Z");
        assert_eq!(
            reset_label(&limit(Some("2026-11-03T00:00:00Z"), None), now),
            "window has reset since"
        );
        assert!(
            reset_label(&limit(Some("2026-11-05T02:30:00Z"), None), now)
                .starts_with("resets in   1d 2h (")
        );
        assert_eq!(
            reset_label(&limit(None, Some("Nov 4 at 1:10pm")), now),
            "resets Nov 4 at 1:10pm"
        );
        assert_eq!(reset_label(&limit(None, None), now), "");
    }

    #[test]
    fn remaining_time_uses_the_two_largest_units() {
        let remaining = |minutes| format_remaining(TimeDelta::minutes(minutes));
        assert_eq!(remaining(6 * 1440 + 23 * 60 + 59), "6d 23h");
        assert_eq!(remaining(1440), "1d 0h");
        assert_eq!(remaining(4 * 60 + 12), "4h 12m");
        assert_eq!(remaining(35), "35m");
    }

    #[test]
    fn text_output_shows_used_and_left_and_says_why_a_tool_has_no_numbers() {
        let usages = [
            ToolUsage {
                tool: "codex",
                recorded_at: None,
                limits: vec![limit(None, Some("Nov 10 at 11am"))],
                error: None,
            },
            ToolUsage::from_result("grok", Err(GROK_UNAVAILABLE.to_string())),
        ];
        // Other tests force color on for the whole process, so it may or may not be here.
        let ansi = regex_lite::Regex::new("\x1b\\[[0-9;]*m").unwrap();
        let text = render_text(&usages, at("2026-11-04T00:00:00Z"));
        assert_eq!(
            ansi.replace_all(&text, ""),
            "codex\n  weekly   60% used   40% left  resets Nov 10 at 11am\n\
             grok\n  only shown by /usage inside the grok TUI\n"
        );
    }

    #[test]
    fn a_failed_tool_serializes_with_its_error_and_no_limits() {
        let usage = ToolUsage::from_result("grok", Err(GROK_UNAVAILABLE.to_string()));
        let value = serde_json::to_value(&usage).unwrap();
        assert_eq!(value["tool"], "grok");
        assert_eq!(value["limits"], serde_json::json!([]));
        assert_eq!(value["error"], GROK_UNAVAILABLE);
    }
}
