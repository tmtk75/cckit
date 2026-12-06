//! `session suspend` and `session resume`: stop a Claude Code process to give its memory
//! back while the session stays on the window's list, then start it again in the tmux pane
//! it ran in.
//!
//! A stopped process's record leaves `sessions.json` (its `SessionEnd` hook removes it, and
//! `sync_sessions` drops whatever is left), and making `is_stale` spare it would mislead
//! every other reader: `snapshot` and `restore` would count it as running, and the terminal
//! lookups behind `bookmark --current` would find it once something else runs in the pane.
//! Suspended sessions are therefore kept in a file of their own, `suspended.json`, the way
//! bookmarks are. Each entry carries a copy of the record, for the window's row, and the
//! pane it ran in, which `snapshot::plan` finds again just as `session restore` does after a
//! reboot (pane ids are renumbered by a new tmux server, so the place is kept by tmux
//! session, window and pane index).

use super::paths;
use super::session::{Session, SessionStatus, SessionStore};
use super::snapshot::{self, Agent, Decision, PaneInfo, SnapPane, Snapshot};
use super::storage::Storage;
use chrono::{DateTime, Utc};
use colored::Colorize;
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const SUSPENDED_FILE: &str = "suspended.json";
const LOCK_FILE: &str = "suspended.lock";
/// How long to wait for the process to exit after SIGTERM. An idle Claude Code exits in
/// about a second.
const EXIT_TIMEOUT: Duration = Duration::from_secs(10);

/// One suspended session.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Suspended {
    pub suspended_at: DateTime<Utc>,
    /// The record as it was when the process was stopped.
    pub session: Session,
    /// The tmux pane it ran in; `None` outside tmux, where it can only be resumed by hand.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<SnapPane>,
}

impl Suspended {
    fn resume_keys(&self) -> String {
        format!(
            "cd {} && {}",
            snapshot::shell_quote(&self.session.cwd),
            Agent::Claude.resume_command(&self.session.session_id)
        )
    }

    fn place_label(&self) -> String {
        match &self.place {
            Some(p) => format!("{}:{}.{}", p.tmux_session, p.window, p.pane_index),
            None => "not in tmux".to_string(),
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct SuspendedBook {
    #[serde(default)]
    pub entries: Vec<Suspended>,
}

pub struct SuspendedStore {
    path: PathBuf,
    lock_path: PathBuf,
}

impl Default for SuspendedStore {
    fn default() -> Self {
        Self::new()
    }
}

impl SuspendedStore {
    pub fn new() -> Self {
        Self::at(&paths::data_dir())
    }

    pub fn at(dir: &Path) -> Self {
        Self {
            path: dir.join(SUSPENDED_FILE),
            lock_path: dir.join(LOCK_FILE),
        }
    }

    pub fn load(&self) -> io::Result<SuspendedBook> {
        if !self.path.exists() {
            return Ok(SuspendedBook::default());
        }
        let content = fs::read_to_string(&self.path)?;
        serde_json::from_str(&content).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{}: {e}", self.path.display()),
            )
        })
    }

    /// Read, change and write back under an exclusive lock.
    pub fn with_lock<T>(&self, f: impl FnOnce(&mut SuspendedBook) -> T) -> io::Result<T> {
        let dir = self
            .path
            .parent()
            .ok_or_else(|| io::Error::other("invalid data path"))?;
        fs::create_dir_all(dir)?;
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&self.lock_path)?;
        lock.lock_exclusive()?;
        let mut book = self.load()?;
        let result = f(&mut book);
        let tmp = dir.join(format!("{SUSPENDED_FILE}.tmp.{}", std::process::id()));
        {
            let mut file = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&tmp)?;
            file.write_all(serde_json::to_string_pretty(&book)?.as_bytes())?;
            file.sync_all()?;
        }
        fs::rename(&tmp, &self.path)?;
        lock.unlock()?;
        Ok(result)
    }
}

/// Newest `updated_at` per session id among the records `alive` accepts.
fn live_ids(
    store: &SessionStore,
    alive: impl Fn(&Session) -> bool,
) -> HashMap<String, DateTime<Utc>> {
    let mut live: HashMap<String, DateTime<Utc>> = HashMap::new();
    for s in store.sessions.values().filter(|s| alive(s)) {
        let at = live.entry(s.session_id.clone()).or_insert(s.updated_at);
        *at = (*at).max(s.updated_at);
    }
    live
}

/// A session that has a live record newer than its suspension has been started again,
/// by `resume`, by hand, or by `cckit-bookmark-resume`.
fn running_again(entry: &Suspended, live: &HashMap<String, DateTime<Utc>>) -> bool {
    live.get(&entry.session.session_id)
        .is_some_and(|at| *at > entry.suspended_at)
}

/// Drop the entries whose session runs again. Returns whether anything was dropped.
fn prune(book: &mut SuspendedBook, live: &HashMap<String, DateTime<Utc>>) -> bool {
    let before = book.entries.len();
    book.entries.retain(|e| !running_again(e, live));
    book.entries.len() != before
}

/// Why a session cannot be suspended, if it cannot.
fn check_suspendable(session: &Session, force: bool) -> Result<(), String> {
    if session.is_subagent() {
        return Err("a subagent cannot be suspended on its own".to_string());
    }
    // Codex is left out for now: its TUI hands turns to a shared app-server daemon, and
    // the pid a hook records may be that daemon rather than the TUI.
    if Agent::of(session) != Some(Agent::Claude) {
        return Err("only Claude Code sessions can be suspended".to_string());
    }
    if session.tty == "unknown" {
        return Err("the session has no terminal to resume it in".to_string());
    }
    if !force
        && matches!(
            session.status,
            SessionStatus::Running | SessionStatus::AwaitingApproval
        )
    {
        return Err(format!(
            "the session is {} (a turn is in progress); wait for it or pass --force",
            session.status
        ));
    }
    Ok(())
}

/// Whether `ps -o tty=,comm=` for the recorded pid names a Claude Code process on the
/// session's terminal. The pid is filled once and never refreshed, so it is checked
/// before anything is signalled.
fn process_matches(ps_line: &str, tty: &str) -> bool {
    let mut fields = ps_line.split_whitespace();
    let (Some(ps_tty), Some(comm)) = (fields.next(), fields.next()) else {
        return false;
    };
    let tty_short = tty.strip_prefix("/dev/").unwrap_or(tty);
    ps_tty == tty_short && comm.rsplit('/').next() == Some("claude")
}

/// The tmux pane on the session's terminal, recorded so `resume` can find it again.
fn place_for(session: &Session, panes: &[PaneInfo]) -> Option<SnapPane> {
    let pane = panes.iter().find(|p| p.tty == session.tty)?;
    Some(SnapPane {
        session_id: session.session_id.clone(),
        agent: Agent::Claude,
        cwd: session.cwd.clone(),
        tmux_session: pane.session.clone(),
        window: pane.window,
        window_name: pane.window_name.clone(),
        pane_index: pane.pane_index,
        pane: pane.pane.clone(),
    })
}

/// The one item whose session id starts with `prefix`.
fn resolve<'a, T>(
    items: impl IntoIterator<Item = &'a T>,
    id_of: impl Fn(&T) -> &str,
    prefix: &str,
    what: &str,
) -> Result<&'a T, String> {
    let mut found: Vec<&T> = Vec::new();
    let mut ids: HashSet<String> = HashSet::new();
    for item in items {
        let id = id_of(item);
        if id.starts_with(prefix) {
            found.push(item);
            ids.insert(id.to_string());
        }
    }
    match ids.len() {
        0 => Err(format!("no {what} session id starts with {prefix}")),
        1 => Ok(found[0]),
        _ => {
            let mut ids: Vec<String> = ids.into_iter().collect();
            ids.sort();
            Err(format!(
                "{prefix} matches {} {what} sessions: {}",
                ids.len(),
                ids.join(", ")
            ))
        }
    }
}

fn pid_alive(pid: u32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Stop the session's Claude Code process and keep the session on the suspended list.
pub fn suspend_session(session: &Session, force: bool) -> Result<Suspended, String> {
    check_suspendable(session, force)?;
    let pid = session
        .pid
        .ok_or("no process id is recorded for the session")?;
    let ps = std::process::Command::new("ps")
        .args(["-o", "tty=,comm=", "-p", &pid.to_string()])
        .output()
        .map_err(|e| format!("ps: {e}"))?;
    if !process_matches(&String::from_utf8_lossy(&ps.stdout), &session.tty) {
        return Err(format!(
            "process {pid} is not the claude on {}; nothing was stopped",
            session.tty
        ));
    }

    let mut entry = Suspended {
        suspended_at: Utc::now(),
        session: session.clone(),
        place: snapshot::list_panes().and_then(|panes| place_for(session, &panes)),
    };
    let id = session.session_id.clone();
    // Written before the signal so the session is never off both lists.
    let store = SuspendedStore::new();
    store
        .with_lock(|book| {
            book.entries.retain(|e| e.session.session_id != id);
            book.entries.push(entry.clone());
        })
        .map_err(|e| e.to_string())?;

    let signalled = std::process::Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .status()
        .is_ok_and(|s| s.success());
    let deadline = Instant::now() + EXIT_TIMEOUT;
    while signalled && pid_alive(pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(200));
    }
    if !signalled || pid_alive(pid) {
        let _ = store.with_lock(|book| book.entries.retain(|e| e.session.session_id != id));
        return Err(if signalled {
            format!(
                "claude ({pid}) is still running {}s after SIGTERM; it was not suspended",
                EXIT_TIMEOUT.as_secs()
            )
        } else {
            format!("could not signal claude ({pid})")
        });
    }

    // Stamped again now that the process is gone: a hook that fired during the wait (a turn
    // ending under --force) left a record newer than the first stamp, and the list would
    // read that as the session running again and drop the entry.
    entry.suspended_at = Utc::now();
    let _ = store.with_lock(|book| {
        book.entries.retain(|e| e.session.session_id != id);
        book.entries.push(entry.clone());
    });
    // The SessionEnd hook normally removes the record already; this covers a hook that did
    // not run, so the row does not show twice until the next sync.
    let _ = Storage::new().with_lock(|s| s.sessions.retain(|_, r| r.session_id != id));
    Ok(entry)
}

/// The pane to resume in. While the tmux server the session ran under is still up, the
/// recorded pane id names the pane, so it is tried first. The window name cannot be
/// trusted the same way: it is usually the one tmux's automatic rename gave the window
/// while claude ran (`claude`), it reads `zsh` once claude has exited, and another window
/// may still be called `claude`. After a tmux restart the ids are new, and the pane is
/// found the way `session restore` finds one.
fn decide(
    entry: &Suspended,
    place: &SnapPane,
    panes: &[PaneInfo],
    dir_exists: impl Fn(&str) -> bool,
) -> Option<Decision> {
    let same_pane = panes.iter().find(|p| {
        p.pane == place.pane
            && p.session == place.tmux_session
            && p.window == place.window
            && p.pane_index == place.pane_index
    });
    let Some(pane) = same_pane else {
        // The index is what stays put: take the name of the window now at the recorded
        // index, so `plan` matches it by index and name rather than moving to whichever
        // window reads `claude` again after a restore.
        let mut place = place.clone();
        if let Some(p) = panes
            .iter()
            .find(|p| p.session == place.tmux_session && p.window == place.window)
        {
            place.window_name = p.window_name.clone();
        }
        let plan_of = Snapshot {
            taken_at: entry.suspended_at,
            panes: vec![place],
            tabs: Vec::new(),
        };
        return snapshot::plan(&plan_of, panes, &HashSet::new(), dir_exists)
            .into_iter()
            .next()
            .map(|(_, d)| d);
    };
    Some(if !dir_exists(&entry.session.cwd) {
        Decision::Skip("directory is gone".to_string())
    } else if !snapshot::is_shell(&pane.command) {
        Decision::Skip(format!("pane {} is running {}", pane.pane, pane.command))
    } else {
        Decision::Resume {
            pane: pane.pane.clone(),
            keys: entry.resume_keys(),
            note: None,
        }
    })
}

/// A resumed session and the pane it now runs in.
pub struct Resumed {
    pub entry: Suspended,
    pub pane: String,
    pub tty: Option<String>,
}

/// Type the resume command into the pane the session ran in.
pub fn resume_entry(entry: &Suspended) -> Result<Resumed, String> {
    let store = SuspendedStore::new();
    let id = entry.session.session_id.clone();
    let live = live_ids(&Storage::new().load(), |s| !Storage::is_stale(s));
    if running_again(entry, &live) {
        let _ = store.with_lock(|book| book.entries.retain(|e| e.session.session_id != id));
        return Err("it is already running again; dropped it from the suspended list".to_string());
    }
    let by_hand = entry.resume_keys();
    let Some(place) = entry.place.clone() else {
        return Err(format!(
            "it did not run in tmux; resume it by hand: {by_hand}"
        ));
    };
    let Some(panes) = snapshot::list_panes() else {
        return Err(format!("tmux is not running; resume it by hand: {by_hand}"));
    };
    let decision = decide(entry, &place, &panes, |d| Path::new(d).is_dir());
    match decision {
        Some(Decision::Resume { pane, keys, .. }) => {
            snapshot::send_keys(&pane, &keys).map_err(|e| format!("{pane}: {e}"))?;
            // The entry stays until the resumed session reports in (`entries_beside` drops
            // it then), so a resume that fails to start does not lose the session.
            let tty = panes.iter().find(|p| p.pane == pane).map(|p| p.tty.clone());
            Ok(Resumed {
                entry: entry.clone(),
                pane,
                tty,
            })
        }
        Some(Decision::Skip(why)) => Err(format!("{why}; resume it by hand: {by_hand}")),
        None => Err(format!(
            "no pane to resume in; resume it by hand: {by_hand}"
        )),
    }
}

/// Forget a suspended session without resuming it. The transcript stays where it is.
pub fn discard(session_id: &str) -> io::Result<bool> {
    SuspendedStore::new().with_lock(|book| {
        let before = book.entries.len();
        book.entries.retain(|e| e.session.session_id != session_id);
        book.entries.len() != before
    })
}

/// The suspended sessions for a list that `store` (already synced) is shown beside, with
/// the ones running again dropped from the file. Stale records are not checked here: the
/// window has just synced the store, and checking would run `ps` per record per refresh.
pub fn entries_beside(store: &SessionStore) -> Vec<Suspended> {
    let suspended = SuspendedStore::new();
    let Ok(mut book) = suspended.load() else {
        return Vec::new();
    };
    let live = live_ids(store, |_| true);
    if prune(&mut book, &live) {
        let _ = suspended.with_lock(|b| {
            prune(b, &live);
        });
    }
    book.entries
}

/// `cckit session suspend <ID>`.
pub fn run_suspend(prefix: &str, force: bool) -> Result<(), String> {
    let store = Storage::new().load();
    let candidates: Vec<&Session> = store
        .sessions
        .values()
        .filter(|s| s.session_id.starts_with(prefix) && !s.is_subagent())
        .filter(|s| !Storage::is_stale(s))
        .collect();
    let first = resolve(
        candidates.iter().copied(),
        |s| &s.session_id,
        prefix,
        "running",
    )?;
    // The same session can briefly have a record per terminal; the newest is the one alive.
    let session = candidates
        .iter()
        .filter(|s| s.session_id == first.session_id)
        .max_by_key(|s| s.updated_at)
        .unwrap_or(&first);
    let entry = suspend_session(session, force)?;
    println!(
        "{} {} {} ({})",
        "suspended".green(),
        entry.session.project_name().bold(),
        entry.session.session_id,
        entry.place_label()
    );
    if entry.place.is_none() {
        println!("resume it by hand: {}", entry.resume_keys());
    }
    Ok(())
}

/// `cckit session resume [ID]`. With no id, lists the suspended sessions.
pub fn run_resume(prefix: Option<&str>) -> Result<(), String> {
    let entries = entries_beside(&Storage::new().load());
    let Some(prefix) = prefix else {
        print_suspended(&entries);
        return Ok(());
    };
    let entry = resolve(&entries, |e| &e.session.session_id, prefix, "suspended")?;
    let resumed = resume_entry(entry)?;
    println!(
        "{} {} {} in {}",
        "resumed".green(),
        resumed.entry.session.project_name().bold(),
        resumed.entry.session.session_id,
        resumed.pane
    );
    Ok(())
}

/// One line per suspended session, newest first.
pub fn print_suspended(entries: &[Suspended]) {
    if entries.is_empty() {
        println!("No suspended sessions");
        return;
    }
    let mut entries: Vec<&Suspended> = entries.iter().collect();
    entries.sort_by_key(|e| std::cmp::Reverse(e.suspended_at));
    for e in entries {
        println!(
            "{} {} {} {} {}",
            "⏸".dimmed(),
            e.session.project_name().bold(),
            e.session.session_id,
            e.place_label().dimmed(),
            super::display::format_relative_time(e.suspended_at).dimmed()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, status: SessionStatus) -> Session {
        let at = Utc::now() - chrono::Duration::minutes(5);
        Session {
            session_id: id.to_string(),
            cwd: format!("/w/{id}"),
            tty: "/dev/ttys037".to_string(),
            status,
            created_at: at,
            updated_at: at,
            last_tool: None,
            last_tool_input: None,
            pid: Some(4242),
            prompt_count: 3,
            compact_count: 0,
            transcript_path: Some(format!("/Users/u/.claude/projects/w/{id}.jsonl")),
            tool_started_at: None,
            last_tool_duration_ms: None,
            tool_count: 5,
            context_used_tokens: None,
            context_max_tokens: None,
            model: Some("claude-opus-5-5".to_string()),
            subagent_name: None,
        }
    }

    fn entry(id: &str, minutes_ago: i64) -> Suspended {
        Suspended {
            suspended_at: Utc::now() - chrono::Duration::minutes(minutes_ago),
            session: session(id, SessionStatus::WaitingInput),
            place: None,
        }
    }

    fn pane(tty: &str) -> PaneInfo {
        PaneInfo {
            tty: tty.to_string(),
            pane: "%7".to_string(),
            session: "work".to_string(),
            window: 2,
            pane_index: 1,
            command: "claude".to_string(),
            window_name: "cckit".to_string(),
        }
    }

    #[test]
    fn an_idle_claude_session_can_be_suspended() {
        assert!(check_suspendable(&session("a", SessionStatus::WaitingInput), false).is_ok());
        assert!(check_suspendable(&session("a", SessionStatus::Stopped), false).is_ok());
    }

    #[test]
    fn a_turn_in_progress_needs_force() {
        for status in [SessionStatus::Running, SessionStatus::AwaitingApproval] {
            let s = session("a", status);
            assert!(
                check_suspendable(&s, false)
                    .unwrap_err()
                    .contains("--force")
            );
            assert!(check_suspendable(&s, true).is_ok());
        }
    }

    #[test]
    fn codex_subagents_and_terminal_less_sessions_are_refused() {
        let mut codex = session("a", SessionStatus::WaitingInput);
        codex.transcript_path = Some("/Users/u/.codex/sessions/a.jsonl".to_string());
        assert!(check_suspendable(&codex, true).is_err());

        let mut sub = session("a", SessionStatus::WaitingInput);
        sub.transcript_path = Some("/Users/u/.claude/projects/w/a/subagents/x.jsonl".to_string());
        assert!(check_suspendable(&sub, true).is_err());

        let mut desktop = session("a", SessionStatus::WaitingInput);
        desktop.tty = "unknown".to_string();
        assert!(check_suspendable(&desktop, true).is_err());
    }

    #[test]
    fn only_a_claude_on_the_sessions_terminal_is_signalled() {
        assert!(process_matches("ttys037  claude\n", "/dev/ttys037"));
        assert!(process_matches(
            "ttys037 /Users/u/.local/bin/claude",
            "/dev/ttys037"
        ));
        // The pid was reused by something else, or moved terminal.
        assert!(!process_matches("ttys037  zsh", "/dev/ttys037"));
        assert!(!process_matches("ttys040  claude", "/dev/ttys037"));
        // Gone: ps prints nothing.
        assert!(!process_matches("", "/dev/ttys037"));
    }

    #[test]
    fn the_place_is_the_pane_on_the_sessions_terminal() {
        let s = session("a", SessionStatus::WaitingInput);
        let place = place_for(&s, &[pane("/dev/ttys001"), pane("/dev/ttys037")]).unwrap();
        assert_eq!(place.tmux_session, "work");
        assert_eq!((place.window, place.pane_index), (2, 1));
        assert_eq!(place.cwd, "/w/a");
        assert!(place_for(&s, &[pane("/dev/ttys001")]).is_none());
    }

    #[test]
    fn an_entry_is_dropped_once_its_session_runs_again() {
        let mut book = SuspendedBook {
            entries: vec![entry("a", 10), entry("b", 10), entry("c", 10)],
        };
        let mut store = SessionStore::default();
        // `a` was resumed: a record newer than the suspension.
        let mut a = session("a", SessionStatus::WaitingInput);
        a.updated_at = Utc::now();
        store.sessions.insert(a.key(), a);
        // `b` has a record from before the suspension (the hook had not removed it yet).
        let mut b = session("b", SessionStatus::WaitingInput);
        b.updated_at = Utc::now() - chrono::Duration::minutes(20);
        store.sessions.insert(b.key(), b);

        assert!(prune(&mut book, &live_ids(&store, |_| true)));
        let left: Vec<&str> = book
            .entries
            .iter()
            .map(|e| e.session.session_id.as_str())
            .collect();
        assert_eq!(left, ["b", "c"]);
        assert!(!prune(&mut book, &live_ids(&store, |_| true)));
    }

    #[test]
    fn a_prefix_must_name_one_session() {
        let entries = vec![entry("abc1", 1), entry("abd2", 1)];
        fn id(e: &Suspended) -> &str {
            &e.session.session_id
        }
        assert_eq!(
            resolve(&entries, id, "abc", "suspended")
                .unwrap()
                .session
                .session_id,
            "abc1"
        );
        assert!(
            resolve(&entries, id, "ab", "suspended")
                .unwrap_err()
                .contains("matches 2")
        );
        assert!(
            resolve(&entries, id, "x", "suspended")
                .unwrap_err()
                .starts_with("no suspended")
        );
    }

    #[test]
    fn the_store_round_trips_and_starts_empty() {
        let dir = std::env::temp_dir().join(format!("cckit-suspend-test-{}", std::process::id()));
        let store = SuspendedStore::at(&dir);
        assert!(store.load().unwrap().entries.is_empty());
        store.with_lock(|b| b.entries.push(entry("a", 1))).unwrap();
        let book = store.load().unwrap();
        assert_eq!(book.entries.len(), 1);
        assert_eq!(book.entries[0].session.session_id, "a");
        let _ = fs::remove_dir_all(&dir);
    }

    fn placed(e: &mut Suspended) -> SnapPane {
        let place = place_for(&e.session, &[pane("/dev/ttys037")]).unwrap();
        e.place = Some(place.clone());
        place
    }

    fn shell(mut p: PaneInfo, id: &str, window: u32, name: &str) -> PaneInfo {
        p.pane = id.to_string();
        p.window = window;
        p.window_name = name.to_string();
        p.command = "zsh".to_string();
        p
    }

    #[test]
    fn the_recorded_pane_id_wins_over_a_window_still_named_claude() {
        let mut e = entry("a", 1);
        let place = placed(&mut e);
        // The suspended window was auto-renamed to zsh; another window still reads claude
        // and has a pane at the same index.
        let panes = [
            shell(pane("/dev/ttys037"), "%7", 2, "zsh"),
            shell(pane("/dev/ttys050"), "%9", 4, "cckit"),
        ];
        match decide(&e, &place, &panes, |_| true) {
            Some(Decision::Resume { pane, keys, .. }) => {
                assert_eq!(pane, "%7");
                assert_eq!(keys, "cd /w/a && claude --resume a");
            }
            other => panic!("expected a resume in %7, got {other:?}"),
        }
    }

    #[test]
    fn after_a_tmux_restart_the_index_wins_over_a_window_named_claude_again() {
        let mut e = entry("a", 1);
        let mut place = placed(&mut e);
        // Recorded while claude ran, so tmux had auto-renamed the window.
        place.window_name = "claude".to_string();
        e.place = Some(place.clone());
        // New server: the recorded window (2) now reads zsh, and window 4 runs another
        // claude after `restore --execute`, with a shell pane at the same index.
        let panes = [
            shell(pane("/dev/ttys003"), "%1", 2, "zsh"),
            shell(pane("/dev/ttys004"), "%2", 4, "claude"),
        ];
        assert!(matches!(
            decide(&e, &place, &panes, |_| true),
            Some(Decision::Resume { pane, .. }) if pane == "%1"
        ));
    }

    #[test]
    fn the_recorded_pane_is_refused_when_busy_or_its_directory_is_gone() {
        let mut e = entry("a", 1);
        let place = placed(&mut e);
        let mut busy = shell(pane("/dev/ttys037"), "%7", 2, "vim");
        busy.command = "vim".to_string();
        assert!(matches!(
            decide(&e, &place, &[busy], |_| true),
            Some(Decision::Skip(why)) if why.contains("running vim")
        ));
        let idle = shell(pane("/dev/ttys037"), "%7", 2, "zsh");
        assert!(matches!(
            decide(&e, &place, &[idle], |_| false),
            Some(Decision::Skip(why)) if why.contains("directory")
        ));
    }

    #[test]
    fn after_a_tmux_restart_the_pane_is_found_by_place() {
        let mut e = entry("a", 1);
        let place = placed(&mut e);
        // New server: same session, window and index, new pane id.
        let panes = [shell(pane("/dev/ttys003"), "%1", 2, "cckit")];
        assert!(matches!(
            decide(&e, &place, &panes, |_| true),
            Some(Decision::Resume { pane, .. }) if pane == "%1"
        ));
    }

    #[test]
    fn resuming_by_hand_goes_to_the_sessions_directory() {
        let mut e = entry("a", 1);
        e.session.cwd = "/w/my dir".to_string();
        assert_eq!(e.resume_keys(), "cd '/w/my dir' && claude --resume a");
    }
}
