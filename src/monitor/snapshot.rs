//! `session snapshot` and `session restore`: put AI sessions back into the tmux panes they
//! ran in, after a reboot.
//!
//! tmux-resurrect brings back sessions, windows, panes and their directories, but not
//! which Claude Code or Codex session each pane was running: its save file keeps the
//! command line, and a session started as plain `claude` carries no id there. Claude Code's
//! own registry (`~/.claude/sessions/<pid>.json`) has the id and the pane, but it is an
//! internal file and does not survive the reboot. `snapshot` therefore records, from
//! cckit's own session store, which session runs on which pane, keyed by tmux session,
//! window index and pane index (pane ids are renumbered by every new tmux server).
//! It is meant to run from resurrect's post-save hook so the two describe the same moment.
//! `restore` reads it back after resurrect has rebuilt the layout and types the resume
//! command into each pane.

use super::paths;
use super::session::{Session, SessionStore};
use super::storage::Storage;
use super::theme::AgentType;
use chrono::{DateTime, Local, Utc};
use colored::Colorize;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const SNAPSHOT_DIR: &str = "tmux-snapshots";
/// Snapshots kept. One per resurrect save; older ones are only there to step back past a
/// save taken after the reboot, before anything was restored.
const KEEP: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Agent {
    Claude,
    Codex,
}

impl Agent {
    /// The transcript location decides; the model is the fallback for a record whose
    /// transcript path is not known yet. Grok and Antigravity have no resume by id that
    /// cckit can type, so they are left out.
    pub(super) fn of(session: &Session) -> Option<Self> {
        if let Some(path) = session.transcript_path.as_deref() {
            if path.contains("/.claude/") {
                return Some(Self::Claude);
            }
            if path.contains("/.codex/") {
                return Some(Self::Codex);
            }
            return None;
        }
        match session.agent_type() {
            AgentType::Claude => Some(Self::Claude),
            AgentType::Codex => Some(Self::Codex),
            _ => None,
        }
    }

    pub(super) fn resume_command(self, session_id: &str) -> String {
        match self {
            Self::Claude => format!("claude --resume {session_id}"),
            Self::Codex => format!("codex resume {session_id}"),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Snapshot {
    pub taken_at: DateTime<Utc>,
    pub panes: Vec<SnapPane>,
    #[serde(default)]
    pub tabs: Vec<SnapTab>,
}

/// A Ghostty tab and the tmux session it was attached to. The tab is known by its name
/// override (the title set with "Change Tab Title"): Ghostty's `window-save-state` brings
/// that back after a restart, while window and tab ids are new.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapTab {
    pub tab_name: String,
    pub tmux_session: String,
}

/// One session and the pane it ran in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapPane {
    pub session_id: String,
    pub agent: Agent,
    pub cwd: String,
    pub tmux_session: String,
    pub window: u32,
    pub window_name: String,
    pub pane_index: u32,
    /// Informational only: the id is renumbered when the tmux server restarts.
    pub pane: String,
}

/// One line of `tmux list-panes -a`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PaneInfo {
    pub(super) tty: String,
    pub(super) pane: String,
    pub(super) session: String,
    pub(super) window: u32,
    pub(super) pane_index: u32,
    pub(super) command: String,
    pub(super) window_name: String,
}

/// Tab-separated; the window name goes last since it is free text.
const PANE_FORMAT: &str = "#{pane_tty}\t#{pane_id}\t#{session_name}\t#{window_index}\t#{pane_index}\t#{pane_current_command}\t#{window_name}";

fn parse_panes(listing: &str) -> Vec<PaneInfo> {
    listing
        .lines()
        .filter_map(|line| {
            let mut f = line.splitn(7, '\t');
            Some(PaneInfo {
                tty: f.next()?.to_string(),
                pane: f.next()?.to_string(),
                session: f.next()?.to_string(),
                window: f.next()?.parse().ok()?,
                pane_index: f.next()?.parse().ok()?,
                command: f.next()?.to_string(),
                window_name: f.next().unwrap_or_default().to_string(),
            })
        })
        .collect()
}

/// Every pane of the running tmux server, or `None` when there is no server.
pub(super) fn list_panes() -> Option<Vec<PaneInfo>> {
    let out = std::process::Command::new("tmux")
        .args(["list-panes", "-a", "-F", PANE_FORMAT])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(parse_panes(&String::from_utf8_lossy(&out.stdout)))
}

/// A pane or tab sitting at a shell prompt. Login shells are reported as `-zsh` by tmux
/// and as `-/bin/zsh` by `ps`.
pub(super) fn is_shell(command: &str) -> bool {
    let command = command.trim().trim_start_matches('-');
    matches!(
        command.rsplit('/').next().unwrap_or(command),
        "zsh" | "bash" | "fish" | "sh"
    )
}

/// The sessions to record: per terminal, the newest live main session, placed on the
/// tmux pane sitting on that terminal. A terminal holds one session at a time, and a
/// subagent shares its parent's terminal, so the newest non-subagent record is the one
/// running there. When every record on a terminal reads as a subagent the newest is
/// taken anyway, as `bookmark --current` does: the counter heuristic in `is_subagent`
/// also matches a main session whose record was recreated by a tool call, until its next
/// prompt. Returns the panes and the sessions left out with the reason.
fn take(
    store: &SessionStore,
    panes: &[PaneInfo],
    alive: impl Fn(&Session) -> bool,
) -> (Vec<SnapPane>, Vec<(String, &'static str)>) {
    let mut newest: HashMap<&str, &Session> = HashMap::new();
    for s in store.sessions.values() {
        // A record known to be a subagent never stands for the terminal; only the
        // counter heuristic is second-guessed below.
        let definitely_subagent = s.subagent_name.is_some()
            || s.transcript_path
                .as_deref()
                .is_some_and(|p| p.contains("/subagents/"));
        if s.tty == "unknown" || definitely_subagent || !alive(s) {
            continue;
        }
        let slot = newest.entry(s.tty.as_str()).or_insert(s);
        // (is a main session, newer) wins.
        if (!s.is_subagent(), s.updated_at) > (!slot.is_subagent(), slot.updated_at) {
            *slot = s;
        }
    }

    let mut taken = Vec::new();
    let mut left_out = Vec::new();
    for (tty, s) in newest {
        let Some(pane) = panes.iter().find(|p| p.tty == tty) else {
            left_out.push((s.cwd.clone(), "not in tmux"));
            continue;
        };
        let Some(agent) = Agent::of(s) else {
            left_out.push((s.cwd.clone(), "no resume by id for this tool"));
            continue;
        };
        taken.push(SnapPane {
            session_id: s.session_id.clone(),
            agent,
            cwd: s.cwd.clone(),
            tmux_session: pane.session.clone(),
            window: pane.window,
            window_name: pane.window_name.clone(),
            pane_index: pane.pane_index,
            pane: pane.pane.clone(),
        });
    }
    taken.sort_by(|a, b| {
        (&a.tmux_session, a.window, a.pane_index).cmp(&(&b.tmux_session, b.window, b.pane_index))
    });
    left_out.sort();
    (taken, left_out)
}

/// One Ghostty tab: its name override (empty when the title was never set) and the pid of
/// the foreground process in its focused terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
struct GhosttyTab {
    name: String,
    pid: u32,
}

fn parse_ghostty_tabs(listing: &str) -> Vec<GhosttyTab> {
    listing
        .lines()
        .filter_map(|line| {
            let (name, pid) = line.rsplit_once('\t')?;
            Some(GhosttyTab {
                name: name.to_string(),
                pid: pid.trim().parse().ok()?,
            })
        })
        .collect()
}

/// Every Ghostty tab, or none when Ghostty is not running (the check keeps AppleScript
/// from launching it). Tab titles that were never set are dynamic, so only name
/// overrides identify a tab across a restart.
#[cfg(target_os = "macos")]
fn list_ghostty_tabs() -> Result<Vec<GhosttyTab>, String> {
    const SCRIPT: &str = r#"if application "Ghostty" is not running then return ""
tell application "Ghostty"
    set out to ""
    repeat with w in windows
        repeat with t in tabs of w
            set out to out & (name override of t) & (character id 9) & (pid of focused terminal of t) & (character id 10)
        end repeat
    end repeat
    return out
end tell"#;
    let out = std::process::Command::new("osascript")
        .args(["-e", SCRIPT])
        .output()
        .map_err(|e| format!("could not run osascript: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(parse_ghostty_tabs(&String::from_utf8_lossy(&out.stdout)))
}

#[cfg(not(target_os = "macos"))]
fn list_ghostty_tabs() -> Result<Vec<GhosttyTab>, String> {
    Ok(Vec::new())
}

/// tmux clients as (client pid, tmux session). A tab attached to tmux has the client as
/// its foreground process, which is how a tab is tied to a session.
fn list_clients() -> Vec<(u32, String)> {
    let Ok(out) = std::process::Command::new("tmux")
        .args(["list-clients", "-F", "#{client_pid}\t#{session_name}"])
        .output()
    else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let (pid, session) = line.split_once('\t')?;
            Some((pid.parse().ok()?, session.to_string()))
        })
        .collect()
}

/// The tabs to record: those with a name override that no other tab shares, showing a
/// tmux client.
fn take_tabs(tabs: &[GhosttyTab], clients: &[(u32, String)]) -> Vec<SnapTab> {
    tabs.iter()
        .filter(|t| !t.name.is_empty() && tabs.iter().filter(|o| o.name == t.name).count() == 1)
        .filter_map(|t| {
            let (_, session) = clients.iter().find(|(pid, _)| *pid == t.pid)?;
            Some(SnapTab {
                tab_name: t.name.clone(),
                tmux_session: session.clone(),
            })
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TabDecision {
    Attach,
    Skip(String),
}

/// Decide, per recorded tab, whether to type `tmux attach` into it. Only a tab Ghostty
/// brought back at a shell prompt is used; no tab is opened, so nothing is duplicated
/// when the restored tabs are there.
fn plan_tabs(
    recorded: &[SnapTab],
    tabs: &[GhosttyTab],
    sessions: &HashSet<String>,
    attached: &HashSet<String>,
    command_of: impl Fn(u32) -> Option<String>,
) -> Vec<(SnapTab, TabDecision)> {
    recorded
        .iter()
        .map(|rec| {
            let decision = if !sessions.contains(&rec.tmux_session) {
                TabDecision::Skip(format!("no tmux session {}", rec.tmux_session))
            } else if attached.contains(&rec.tmux_session) {
                TabDecision::Skip("already attached".to_string())
            } else {
                let named: Vec<&GhosttyTab> =
                    tabs.iter().filter(|t| t.name == rec.tab_name).collect();
                match named.as_slice() {
                    [] => TabDecision::Skip("no tab with that name".to_string()),
                    [tab] => match command_of(tab.pid) {
                        Some(cmd) if is_shell(&cmd) => TabDecision::Attach,
                        Some(cmd) => TabDecision::Skip(format!("tab is running {}", cmd.trim())),
                        None => TabDecision::Skip("tab has no foreground process".to_string()),
                    },
                    more => TabDecision::Skip(format!("{} tabs with that name", more.len())),
                }
            };
            (rec.clone(), decision)
        })
        .collect()
}

fn command_of(pid: u32) -> Option<String> {
    let out = std::process::Command::new("ps")
        .args(["-o", "comm=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    let comm = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!comm.is_empty()).then_some(comm)
}

/// Type `tmux attach` into the tab named `tab_name` and press Enter. `input text` pastes,
/// so the shell holds the line until the Enter key arrives.
#[cfg(target_os = "macos")]
fn attach_tab(tab_name: &str, tmux_session: &str) -> Result<(), String> {
    const SCRIPT: &str = r#"on run argv
    set wanted to item 1 of argv
    set cmd to item 2 of argv
    tell application "Ghostty"
        repeat with w in windows
            repeat with t in tabs of w
                -- AppleScript compares text ignoring case unless told otherwise; the
                -- plan matched names exactly, so this has to as well.
                considering case
                    set hit to (name override of t is wanted)
                end considering
                if hit then
                    set ft to focused terminal of t
                    input text cmd to ft
                    send key "enter" to ft
                    return "ok"
                end if
            end repeat
        end repeat
    end tell
    return ""
end run"#;
    let cmd = format!(
        "tmux attach -t {}",
        shell_quote(&format!("={tmux_session}"))
    );
    let out = std::process::Command::new("osascript")
        .args(["-e", SCRIPT, tab_name, &cmd])
        .output()
        .map_err(|e| format!("could not run osascript: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    if String::from_utf8_lossy(&out.stdout).trim() != "ok" {
        return Err("the tab is gone".to_string());
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn attach_tab(_tab_name: &str, _tmux_session: &str) -> Result<(), String> {
    Err("Ghostty tabs are only restored on macOS".to_string())
}

fn snapshot_dir() -> PathBuf {
    paths::data_dir().join(SNAPSHOT_DIR)
}

/// Snapshot files, oldest first. Names are timestamps, so name order is time order.
fn snapshot_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|x| x == "json"))
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    files
}

fn write_atomic(path: &Path, content: &str) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("invalid snapshot path"))?;
    fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".snapshot.tmp.{}", std::process::id()));
    {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path)
}

/// `cckit session snapshot`. An empty result is not written: a save fired right after a
/// reboot, before anything was restored, would otherwise bury the snapshot worth
/// restoring under one with nothing in it.
pub fn run_snapshot() -> Result<(), String> {
    let Some(panes) = list_panes() else {
        return Err("tmux is not running".to_string());
    };
    let store = Storage::new().load();
    let (taken, left_out) = take(&store, &panes, |s| !Storage::is_stale(s));
    for (cwd, why) in &left_out {
        println!("  {} {} ({why})", "skip".dimmed(), short_path(cwd));
    }
    // A tab record is a convenience on top of the panes, so a failure to read the tabs
    // still writes the panes.
    let tabs = match list_ghostty_tabs() {
        Ok(tabs) => take_tabs(&tabs, &list_clients()),
        Err(e) => {
            eprintln!("could not read Ghostty tabs: {e}");
            Vec::new()
        }
    };
    if taken.is_empty() && tabs.is_empty() {
        println!("no AI session runs in a tmux pane and no named tab shows tmux; nothing written");
        return Ok(());
    }

    let now = Utc::now();
    let dir = snapshot_dir();
    let path = dir.join(format!(
        "{}.json",
        now.with_timezone(&Local).format("%Y%m%dT%H%M%S")
    ));
    let snapshot = Snapshot {
        taken_at: now,
        panes: taken,
        tabs,
    };
    let content = serde_json::to_string_pretty(&snapshot).map_err(|e| e.to_string())?;
    write_atomic(&path, &content).map_err(|e| format!("{}: {e}", path.display()))?;

    let files = snapshot_files(&dir);
    for old in files.iter().take(files.len().saturating_sub(KEEP)) {
        let _ = fs::remove_file(old);
    }
    println!(
        "recorded {} session(s) and {} tab(s) to {}",
        snapshot.panes.len(),
        snapshot.tabs.len(),
        path.display()
    );
    Ok(())
}

/// What `restore` does with one recorded session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Decision {
    /// Type `keys` into `pane`; `note` says what differed from the record, if anything.
    Resume {
        pane: String,
        keys: String,
        note: Option<String>,
    },
    Skip(String),
}

/// Decide, per recorded session, which pane to type into. The window is found by index
/// and name together; failing that by its name alone (a window that moved), and failing
/// that by index alone, noting the new name (an automatically renamed window reads `zsh`
/// after a restore where it read `claude` before). Panes are claimed in that order across
/// the whole snapshot, so an index-only guess never takes the pane a later record finds by
/// name. Only a pane at a shell prompt is typed into: anything else would get the command
/// as its input.
pub(super) fn plan(
    snapshot: &Snapshot,
    panes: &[PaneInfo],
    running: &HashSet<String>,
    dir_exists: impl Fn(&str) -> bool,
) -> Vec<(SnapPane, Decision)> {
    let found: Vec<Result<Found, String>> = snapshot
        .panes
        .iter()
        .map(|rec| locate(rec, panes, running, &dir_exists))
        .collect();
    let mut order: Vec<usize> = (0..found.len()).collect();
    order.sort_by_key(|&i| found[i].as_ref().map(|f| f.by).ok());
    let mut used: HashSet<&str> = HashSet::new();
    let mut decisions: Vec<Option<Decision>> = vec![None; found.len()];
    for i in order {
        let rec = &snapshot.panes[i];
        decisions[i] = Some(match &found[i] {
            Err(why) => Decision::Skip(why.clone()),
            Ok(f) if !used.insert(f.pane.pane.as_str()) => {
                Decision::Skip(format!("pane {} already taken", f.pane.pane))
            }
            Ok(f) => Decision::Resume {
                pane: f.pane.pane.clone(),
                keys: format!(
                    "cd {} && {}",
                    shell_quote(&rec.cwd),
                    rec.agent.resume_command(&rec.session_id)
                ),
                note: f.note.clone(),
            },
        });
    }
    snapshot
        .panes
        .iter()
        .cloned()
        .zip(decisions.into_iter().flatten())
        .collect()
}

/// How a recorded window was found again, in the order `plan` lets them claim panes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum FoundBy {
    IndexAndName,
    Name,
    Index,
}

/// The pane a recorded session would be resumed in, before panes are handed out.
struct Found<'a> {
    pane: &'a PaneInfo,
    by: FoundBy,
    note: Option<String>,
}

fn locate<'a>(
    rec: &SnapPane,
    panes: &'a [PaneInfo],
    running: &HashSet<String>,
    dir_exists: &impl Fn(&str) -> bool,
) -> Result<Found<'a>, String> {
    if running.contains(&rec.session_id) {
        return Err("already running".to_string());
    }
    if !dir_exists(&rec.cwd) {
        return Err("directory is gone".to_string());
    }
    let in_session: Vec<&PaneInfo> = panes
        .iter()
        .filter(|p| p.session == rec.tmux_session)
        .collect();
    if in_session.is_empty() {
        return Err(format!("no tmux session {}", rec.tmux_session));
    }

    let by_name: HashSet<u32> = in_session
        .iter()
        .filter(|p| p.window_name == rec.window_name)
        .map(|p| p.window)
        .collect();
    let (window, by, note) = if by_name.contains(&rec.window) {
        (rec.window, FoundBy::IndexAndName, None)
    } else if by_name.len() == 1 {
        let w = *by_name.iter().next().unwrap();
        (w, FoundBy::Name, Some(format!("window moved to {w}")))
    } else if let Some(p) = in_session.iter().find(|p| p.window == rec.window) {
        (
            rec.window,
            FoundBy::Index,
            Some(format!("window now named {}", p.window_name)),
        )
    } else {
        return Err(format!("no window {} ({})", rec.window, rec.window_name));
    };

    let Some(pane) = in_session
        .iter()
        .find(|p| p.window == window && p.pane_index == rec.pane_index)
    else {
        return Err(format!("no pane {window}.{}", rec.pane_index));
    };
    if !is_shell(&pane.command) {
        return Err(format!("pane {} is running {}", pane.pane, pane.command));
    }
    Ok(Found { pane, by, note })
}

/// Quote a word for the shell the keys are typed into. `=` is quoted because zsh expands
/// a leading `=cmd` to the command's path, which would break `-t =session`.
pub(super) fn shell_quote(s: &str) -> String {
    let safe = !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-+@%:,".contains(c));
    if safe {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

pub(super) fn short_path(path: &str) -> String {
    match dirs::home_dir() {
        Some(home) => {
            let home = home.to_string_lossy();
            match path.strip_prefix(home.as_ref()) {
                Some(rest) => format!("~{rest}"),
                None => path.to_string(),
            }
        }
        None => path.to_string(),
    }
}

fn load_snapshot(from: Option<&Path>) -> Result<(PathBuf, Snapshot), String> {
    let path = match from {
        Some(p) => p.to_path_buf(),
        None => snapshot_files(&snapshot_dir())
            .pop()
            .ok_or_else(|| format!("no snapshot in {}", snapshot_dir().display()))?,
    };
    let content = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let snapshot =
        serde_json::from_str(&content).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((path, snapshot))
}

/// `cckit session restore`. Dry run unless `execute`.
pub fn run_restore(from: Option<&Path>, execute: bool, interval_secs: u64) -> Result<(), String> {
    let (path, snapshot) = load_snapshot(from)?;
    let Some(panes) = list_panes() else {
        return Err("tmux is not running; restore the layout first (tmux-resurrect)".to_string());
    };
    // A session whose record moved after the snapshot was taken has been started again
    // since, by hand or by an earlier restore.
    let store = Storage::new().load();
    let running: HashSet<String> = store
        .sessions
        .values()
        .filter(|s| s.updated_at > snapshot.taken_at && !Storage::is_stale(s))
        .map(|s| s.session_id.clone())
        .collect();
    let decisions = plan(&snapshot, &panes, &running, |d| Path::new(d).is_dir());

    println!(
        "snapshot {} ({})",
        snapshot
            .taken_at
            .with_timezone(&Local)
            .format("%Y-%m-%d %H:%M"),
        path.display().to_string().dimmed()
    );

    let mut to_attach = Vec::new();
    if !snapshot.tabs.is_empty() {
        let tabs = list_ghostty_tabs().unwrap_or_else(|e| {
            eprintln!("could not read Ghostty tabs: {e}");
            Vec::new()
        });
        let sessions: HashSet<String> = panes.iter().map(|p| p.session.clone()).collect();
        let attached: HashSet<String> = list_clients().into_iter().map(|(_, s)| s).collect();
        for (rec, decision) in plan_tabs(&snapshot.tabs, &tabs, &sessions, &attached, command_of) {
            let what = format!("tab {} → tmux {}", rec.tab_name, rec.tmux_session);
            match decision {
                TabDecision::Attach => {
                    println!("  {} {what}", "attach".green());
                    to_attach.push(rec);
                }
                TabDecision::Skip(why) => println!("  {} {what} ({why})", "skip  ".yellow()),
            }
        }
    }

    let mut to_resume = Vec::new();
    for (rec, decision) in &decisions {
        let place = format!("{}:{}.{}", rec.tmux_session, rec.window, rec.pane_index);
        let what = format!(
            "{} {}  {}",
            rec.agent.label(),
            &rec.session_id[..rec.session_id.len().min(8)],
            short_path(&rec.cwd)
        );
        match decision {
            Decision::Resume { pane, keys, note } => {
                let note = note
                    .as_deref()
                    .map(|n| format!(" ({n})"))
                    .unwrap_or_default();
                println!(
                    "  {} {place} {} {what}{}",
                    "resume".green(),
                    pane.dimmed(),
                    note.dimmed()
                );
                to_resume.push((pane.clone(), keys.clone()));
            }
            Decision::Skip(why) => {
                println!("  {} {place} {what} ({why})", "skip  ".yellow());
            }
        }
    }

    if to_resume.is_empty() && to_attach.is_empty() {
        println!("nothing to restore");
        return Ok(());
    }
    if !execute {
        println!(
            "{} tab(s) to attach and {} session(s) to resume. Run with --execute to type the commands into them.",
            to_attach.len(),
            to_resume.len()
        );
        return Ok(());
    }
    // Tabs first: attaching only shows a tmux session, and it puts the panes in view
    // before the sessions start in them.
    let mut attached_count = 0;
    for rec in &to_attach {
        match attach_tab(&rec.tab_name, &rec.tmux_session) {
            Ok(()) => attached_count += 1,
            Err(e) => eprintln!("tab {}: {e}", rec.tab_name),
        }
    }
    for (i, (pane, keys)) in to_resume.iter().enumerate() {
        if i > 0 {
            // Starting them all at once makes every one of them slow to come up.
            std::thread::sleep(std::time::Duration::from_secs(interval_secs));
        }
        send_keys(pane, keys).map_err(|e| format!("{pane}: {e}"))?;
    }
    println!(
        "attached {} tab(s), resumed {} session(s)",
        attached_count,
        to_resume.len()
    );
    Ok(())
}

/// Type `keys` into `pane` and press Enter. `-l` sends the text literally, so nothing in
/// it is read as a key name.
pub(super) fn send_keys(pane: &str, keys: &str) -> Result<(), String> {
    for args in [
        vec!["send-keys", "-t", pane, "-l", "--", keys],
        vec!["send-keys", "-t", pane, "Enter"],
    ] {
        let status = std::process::Command::new("tmux")
            .args(&args)
            .status()
            .map_err(|e| e.to_string())?;
        if !status.success() {
            return Err("tmux send-keys failed".to_string());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitor::session::SessionStatus;

    fn session(id: &str, tty: &str, transcript: &str, minutes: i64) -> Session {
        let at = Utc::now() - chrono::Duration::minutes(minutes);
        Session {
            session_id: id.to_string(),
            cwd: format!("/w/{id}"),
            tty: tty.to_string(),
            status: SessionStatus::WaitingInput,
            created_at: at,
            updated_at: at,
            last_tool: None,
            last_tool_input: None,
            pid: None,
            prompt_count: 1,
            compact_count: 0,
            transcript_path: Some(transcript.to_string()),
            tool_started_at: None,
            last_tool_duration_ms: None,
            tool_count: 0,
            context_used_tokens: None,
            context_max_tokens: None,
            model: None,
            subagent_name: None,
        }
    }

    fn pane(
        tty: &str,
        id: &str,
        sess: &str,
        win: u32,
        idx: u32,
        cmd: &str,
        name: &str,
    ) -> PaneInfo {
        PaneInfo {
            tty: tty.to_string(),
            pane: id.to_string(),
            session: sess.to_string(),
            window: win,
            pane_index: idx,
            command: cmd.to_string(),
            window_name: name.to_string(),
        }
    }

    fn store(sessions: Vec<Session>) -> SessionStore {
        let mut store = SessionStore::default();
        for s in sessions {
            store.sessions.insert(s.key(), s);
        }
        store
    }

    fn rec(id: &str, sess: &str, win: u32, name: &str, idx: u32) -> SnapPane {
        SnapPane {
            session_id: id.to_string(),
            agent: Agent::Claude,
            cwd: format!("/w/{id}"),
            tmux_session: sess.to_string(),
            window: win,
            window_name: name.to_string(),
            pane_index: idx,
            pane: "%1".to_string(),
        }
    }

    fn snap(panes: Vec<SnapPane>) -> Snapshot {
        Snapshot {
            taken_at: Utc::now(),
            panes,
            tabs: Vec::new(),
        }
    }

    fn tab(name: &str, pid: u32) -> GhosttyTab {
        GhosttyTab {
            name: name.to_string(),
            pid,
        }
    }

    fn snap_tab(name: &str, session: &str) -> SnapTab {
        SnapTab {
            tab_name: name.to_string(),
            tmux_session: session.to_string(),
        }
    }

    #[test]
    fn a_snapshot_without_tabs_still_reads() {
        let s: Snapshot =
            serde_json::from_str(r#"{"taken_at":"2026-11-18T02:46:08Z","panes":[]}"#).unwrap();
        assert!(s.tabs.is_empty());
    }

    #[test]
    fn parse_ghostty_tabs_keeps_empty_names() {
        assert_eq!(
            parse_ghostty_tabs("vrp\t7901\n\t2183\n"),
            vec![tab("vrp", 7901), tab("", 2183)]
        );
    }

    #[test]
    fn take_tabs_ties_a_named_tab_to_the_tmux_client_in_it() {
        let tabs = vec![
            tab("private", 2183),
            tab("", 3000),
            tab("dup", 4000),
            tab("dup", 4001),
            tab("shell", 5000),
        ];
        let clients = vec![
            (2183, "private-8r".to_string()),
            (3000, "unnamed".to_string()),
            (4000, "d1".to_string()),
            (4001, "d2".to_string()),
        ];
        assert_eq!(
            take_tabs(&tabs, &clients),
            vec![snap_tab("private", "private-8r")]
        );
    }

    #[test]
    fn plan_tabs_types_only_into_a_lone_named_tab_at_a_shell() {
        let recorded = vec![
            snap_tab("vrp", "vrp-6"),
            snap_tab("kiicloud", "kiicloud-10"),
            snap_tab("gone", "gone-1"),
            snap_tab("missing", "tank-o"),
            snap_tab("busy", "tank-o"),
            snap_tab("dup", "tank-o"),
        ];
        let tabs = vec![
            tab("vrp", 1),
            tab("kiicloud", 2),
            tab("busy", 3),
            tab("dup", 4),
            tab("dup", 5),
        ];
        let sessions: HashSet<String> = ["vrp-6", "kiicloud-10", "tank-o"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let attached: HashSet<String> = ["kiicloud-10".to_string()].into_iter().collect();
        let got: Vec<TabDecision> = plan_tabs(&recorded, &tabs, &sessions, &attached, |pid| {
            Some(if pid == 3 { "vim" } else { "-/bin/zsh" }.to_string())
        })
        .into_iter()
        .map(|(_, d)| d)
        .collect();
        assert_eq!(
            got,
            vec![
                TabDecision::Attach,
                TabDecision::Skip("already attached".to_string()),
                TabDecision::Skip("no tmux session gone-1".to_string()),
                TabDecision::Skip("no tab with that name".to_string()),
                TabDecision::Skip("tab is running vim".to_string()),
                TabDecision::Skip("2 tabs with that name".to_string()),
            ]
        );
    }

    #[test]
    fn is_shell_reads_tmux_and_ps_spellings() {
        assert!(is_shell("-zsh"));
        assert!(is_shell("-/bin/zsh"));
        assert!(is_shell("/opt/homebrew/bin/fish"));
        assert!(!is_shell("claude"));
        assert!(!is_shell("tmux"));
    }

    #[test]
    fn parse_panes_keeps_spaces_in_window_name() {
        let got = parse_panes("/dev/ttys001\t%3\twork\t2\t1\t-zsh\tmy window\n");
        assert_eq!(
            got,
            vec![pane(
                "/dev/ttys001",
                "%3",
                "work",
                2,
                1,
                "-zsh",
                "my window"
            )]
        );
    }

    #[test]
    fn take_keeps_the_newest_main_session_per_terminal() {
        let mut sub = session(
            "sub",
            "/dev/ttys001",
            "/h/.claude/projects/p/x/subagents/a.jsonl",
            0,
        );
        sub.subagent_name = Some("a".to_string());
        let st = store(vec![
            session("old", "/dev/ttys001", "/h/.claude/projects/p/old.jsonl", 30),
            session("new", "/dev/ttys001", "/h/.claude/projects/p/new.jsonl", 5),
            sub,
            session("cx", "/dev/ttys002", "/h/.codex/sessions/r.jsonl", 1),
            session("gk", "/dev/ttys003", "/h/.grok/sessions/s/x.jsonl", 1),
            session("out", "/dev/ttys009", "/h/.claude/projects/p/out.jsonl", 1),
        ]);
        let panes = vec![
            pane("/dev/ttys001", "%1", "work", 0, 0, "claude", "app"),
            pane("/dev/ttys002", "%2", "work", 1, 1, "codex", "api"),
            pane("/dev/ttys003", "%3", "work", 2, 0, "grok", "g"),
        ];
        let (taken, left_out) = take(&st, &panes, |_| true);
        let ids: Vec<(&str, Agent, u32, u32)> = taken
            .iter()
            .map(|p| (p.session_id.as_str(), p.agent, p.window, p.pane_index))
            .collect();
        assert_eq!(
            ids,
            vec![("new", Agent::Claude, 0, 0), ("cx", Agent::Codex, 1, 1)]
        );
        assert_eq!(
            left_out,
            vec![
                ("/w/gk".to_string(), "no resume by id for this tool"),
                ("/w/out".to_string(), "not in tmux"),
            ]
        );
    }

    #[test]
    fn take_keeps_a_lone_record_that_only_reads_as_a_subagent() {
        // A main session recreated by a tool call: no prompt counted yet.
        let mut s = session(
            "main",
            "/dev/ttys001",
            "/h/.claude/projects/p/main.jsonl",
            1,
        );
        s.prompt_count = 0;
        s.tool_count = 3;
        assert!(s.is_subagent());
        let panes = vec![pane("/dev/ttys001", "%1", "work", 0, 0, "claude", "app")];
        let (taken, _) = take(&store(vec![s]), &panes, |_| true);
        assert_eq!(taken.len(), 1);
        assert_eq!(taken[0].session_id, "main");

        let mut sub = session("sub", "/dev/ttys001", "/h/.claude/projects/p/x.jsonl", 1);
        sub.subagent_name = Some("explorer".to_string());
        assert!(take(&store(vec![sub]), &panes, |_| true).0.is_empty());
    }

    #[test]
    fn take_skips_dead_sessions() {
        let st = store(vec![session(
            "a",
            "/dev/ttys001",
            "/h/.claude/projects/p/a.jsonl",
            1,
        )]);
        let panes = vec![pane("/dev/ttys001", "%1", "work", 0, 0, "zsh", "app")];
        assert!(take(&st, &panes, |_| false).0.is_empty());
    }

    fn decisions(s: &Snapshot, panes: &[PaneInfo], running: &[&str]) -> Vec<Decision> {
        let running = running.iter().map(|s| s.to_string()).collect();
        plan(s, panes, &running, |d| d != "/w/gone")
            .into_iter()
            .map(|(_, d)| d)
            .collect()
    }

    #[test]
    fn plan_types_into_the_recorded_pane() {
        let s = snap(vec![rec("a", "work", 3, "app", 1)]);
        let panes = vec![
            pane("/dev/ttys001", "%7", "work", 3, 0, "zsh", "app"),
            pane("/dev/ttys002", "%8", "work", 3, 1, "-zsh", "app"),
        ];
        assert_eq!(
            decisions(&s, &panes, &[]),
            vec![Decision::Resume {
                pane: "%8".to_string(),
                keys: "cd /w/a && claude --resume a".to_string(),
                note: None,
            }]
        );
    }

    #[test]
    fn plan_follows_a_window_that_moved_and_one_that_was_renamed() {
        let s = snap(vec![
            rec("a", "work", 3, "app", 0),
            rec("b", "work", 5, "claude", 0),
        ]);
        let panes = vec![
            pane("/dev/ttys001", "%7", "work", 4, 0, "zsh", "app"),
            pane("/dev/ttys002", "%8", "work", 5, 0, "zsh", "zsh"),
        ];
        let got = decisions(&s, &panes, &[]);
        assert!(
            matches!(&got[0], Decision::Resume { pane, note: Some(n), .. }
            if pane == "%7" && n == "window moved to 4")
        );
        assert!(
            matches!(&got[1], Decision::Resume { pane, note: Some(n), .. }
            if pane == "%8" && n == "window now named zsh")
        );
    }

    #[test]
    fn plan_skips_what_it_cannot_or_should_not_type_into() {
        let mut gone = rec("g", "work", 0, "app", 0);
        gone.cwd = "/w/gone".to_string();
        let s = snap(vec![
            rec("run", "work", 0, "app", 0),
            gone,
            rec("busy", "work", 0, "app", 0),
            rec("nosess", "other", 0, "app", 0),
            rec("nowin", "work", 9, "nowhere", 0),
            rec("nopane", "work", 0, "app", 4),
        ]);
        let panes = vec![pane("/dev/ttys001", "%7", "work", 0, 0, "vim", "app")];
        let got = decisions(&s, &panes, &["run"]);
        let reasons: Vec<String> = got
            .into_iter()
            .map(|d| match d {
                Decision::Skip(why) => why,
                other => panic!("expected a skip, got {other:?}"),
            })
            .collect();
        assert_eq!(
            reasons,
            vec![
                "already running",
                "directory is gone",
                "pane %7 is running vim",
                "no tmux session other",
                "no window 9 (nowhere)",
                "no pane 0.4",
            ]
        );
    }

    #[test]
    fn plan_never_types_two_sessions_into_one_pane() {
        let s = snap(vec![
            rec("a", "work", 0, "app", 0),
            rec("b", "work", 0, "app", 0),
        ]);
        let panes = vec![pane("/dev/ttys001", "%7", "work", 0, 0, "zsh", "app")];
        let got = decisions(&s, &panes, &[]);
        assert!(matches!(got[0], Decision::Resume { .. }));
        assert_eq!(got[1], Decision::Skip("pane %7 already taken".to_string()));
    }

    #[test]
    fn plan_lets_a_window_found_by_name_win_over_an_index_only_guess() {
        // Window 10 was `devlog` and 11 was `js-box`; after the restore `devlog` is gone
        // and `js-box` sits at 10. The earlier record must not take `js-box` by index.
        let s = snap(vec![
            rec("devlog", "work", 10, "devlog", 0),
            rec("jsbox", "work", 11, "js-box", 0),
        ]);
        let panes = vec![pane("/dev/ttys001", "%22", "work", 10, 0, "zsh", "js-box")];
        let got = decisions(&s, &panes, &[]);
        assert_eq!(got[0], Decision::Skip("pane %22 already taken".to_string()));
        assert!(
            matches!(&got[1], Decision::Resume { pane, keys, note: Some(n) }
            if pane == "%22" && keys.ends_with("--resume jsbox") && n == "window moved to 10")
        );
    }

    #[test]
    fn shell_quote_leaves_plain_paths_and_quotes_the_rest() {
        assert_eq!(shell_quote("/Users/me/src/app-1"), "/Users/me/src/app-1");
        assert_eq!(shell_quote("/Users/me/my dir"), "'/Users/me/my dir'");
        assert_eq!(shell_quote("/a/it's"), r"'/a/it'\''s'");
        assert_eq!(shell_quote("=vrp-6"), "'=vrp-6'");
    }
}
