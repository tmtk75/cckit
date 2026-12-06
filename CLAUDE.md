# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project Overview

cckit (Claude Code Kit) is a Rust CLI toolkit for managing AI coding tool environments (Claude Code, OpenAI Codex, Antigravity and Grok). It provides session monitoring (a macOS window app), project inspection, and cleanup tools. macOS-specific features include the session window app and desktop notifications via native Objective-C bindings.

## Build & Development Commands

**Prerequisites:** `mise` (manages Rust toolchain and tasks — see `mise.toml`)

```bash
# Build
cargo build --release --bins    # or: mise run build

# Test
cargo test                      # or: mise run test

# Lint & Format (CI runs these)
cargo clippy -- -D warnings
cargo fmt --check

# Install locally
cargo install --path .          # or: mise run install

# Run during development
cargo run -- session ls          # list sessions as text
cargo run -- app                 # run macOS window app (also `session` with no subcommand)

# macOS app bundle
mise run build-app              # runs scripts/macos/build_app.sh
```

## Architecture

**Single binary** `cckit` (`src/main.rs` → `src/cli.rs`):
- CLI mode: all subcommands (`cckit session ls` prints the text list)
- App mode: `cckit app` (or `cckit session` with no subcommand) runs the macOS session window; also auto-detected when launched from a .app bundle

There is no terminal TUI anywhere and no menubar icon, by design: the window is the only
live monitor, and `session search` is plain text (or `--json`). Do not reintroduce any of
them (`session ls --menubar`, `app --menubar-only`, the ratatui session monitor and the
ratatui `session search -i` browser were all removed on purpose, and `ratatui` is no longer
a dependency).

**CLI layer** (`src/cli.rs`, ~3300 lines): All subcommand definitions (clap derive), project scanning logic (`ls`, `prune`, `config`, `doctor`, `status`, `permissions`) and YAML frontmatter parsing for skills/agents/commands. The `skill`, `mcp`, `agent`, `marketplace` and `tidy-up` subcommands were removed on purpose: they went unused, and the ones that deleted skills or MCP definitions were run by mistake. Do not reintroduce them.

**Subcommand aliases** are explicit `visible_alias` attributes, not clap's
`infer_subcommands`: `s` is ambiguous between `session` and `status`, so inference
rejects the shortest form anyone actually wants to type. `ls` is `l` at every level;
`session` `s`, `monitor` `mon`, `usage` `u`;
under `session` `s`/`r`/`b` for search/recent/bookmark, and under `bookmark` `s`/`l`/`i`/`t`/`u` (`u` is `update`).
`bookmark ls --group-by` is `-g`, and its values take `p`/`t` aliases (`s b l -g t`);
`--recent` is `-r` (`s b l -r`).
`install`, `uninstall`, `hook`, `sync`, `focus`, `restore`, `suspend` and `resume` are
deliberately left unabbreviated, and `alias_tests` asserts they stay that way: those rewrite
hook configuration, type into tmux panes or end a process, and a one-letter slip should not
reach them. `Cli::command().debug_assert()` runs as a test so a new alias
that collides fails the suite rather than a user's first invocation.

**History module** (`src/history/`): Session search and browsing across past Claude Code transcripts.

| File | Role |
|------|------|
| `mod.rs` | `SearchOpts`, `SessionRecord`, `Turn`, `Hit`, `MatchMode` data models; `run_search` and the progress-reporting scan entry points |
| `bookmark.rs` | `session bookmark`: the `bookmarks.json` store (`Bookmark`, `BookmarkBook`, `BookmarkStore`), id-prefix resolution, `--current` terminal lookup, and the `set`/`ls`/`id`/`tag`/`rm` entry points |
| `loader.rs` | Scan and parse session JSONL transcript files (`collect_session_paths` + `parse_paths`, parsed in parallel via rayon) |
| `search.rs` | AND-term and fuzzy search over session text |
| `format.rs` | Plain text and JSON output formatting |
| `progress.rs` | Determinate scan progress on stderr, drawn only on a TTY and only after a 250ms delay |
| `recent.rs` | `session recent`: age filter, project/branch grouping, one-line-per-session text and flat JSON output |
| `monitor_usage.rs` | `monitor ls`: mine Monitor tool launches from transcripts, group by project and description, cross-check the process table for `--alive`, text and flat JSON output |

`session search` runs the AND-term matcher first and, when it finds nothing, retries the same
corpus with the fuzzy matcher so typos still land (`--exact` disables the retry). The notice is
inline in text output and on stderr under `--json`, which keeps stdout a bare JSON array.
Each hit prints the first prompt, up to three matched prompts (`hit>`, the rest counted as
`(+N more)`) and the last prompt, in session order. Under the exact matcher a matched
prompt is excerpted from 40 characters before its earliest term, so a term deep in a long
prompt still shows; fuzzy hits are shown from the start. `--json` carries every matched
prompt untruncated as `matched_user_texts`.

`session recent` answers "where was I working lately" without a search term: it keeps sessions whose
last activity falls inside `--days N` (default 7), nests them under working directory then git branch,
and prints one line per session (time range, turn count, full session id, first and last user phrase).
The phrase column comes last so the line can be cut to the terminal width without losing the id.
`--limit` caps the session count (0 = no cap) and `--json` emits a flat array for `jq`.

`session bookmark` answers "what was that session about": a name and tags keyed by session
id, kept in `<data_dir>/bookmarks.json` rather than on the `Session` records in
`sessions.json`, which `sync_sessions` wipes once the TTY or process is gone.

**Writing is CLI-only, by design.** A first version opened a picker over every transcript
and it was unusable: this corpus is thousands of files, and a list of them all is not
something a person reads. The workflow is `session search` to find the session, then
`bookmark set <ID>` with a leading fragment of the id. Do not reintroduce a picker: the
point is that writing a bookmark costs one command, not a session in an interactive app.

`attach_bookmarks` is applied inside `scan_all_sessions_with_progress`, so every reader
(`search`, `recent`) sees bookmarks without its own call.
`recent` prints the bookmark at the head of the phrase column (`★name #tag`, magenta) so
no column is added; `search` matches name and tags as well as turn text and reports a
bookmark-only hit as `matches: bookmark`. `--current` finds the
session by terminal: `current_tty` walks up to five levels of the process tree because a
command run from a tool call sits in a shell with no controlling terminal, and a `tty` of
`unknown` matches nothing (Codex Desktop sessions record `unknown` too, so matching on it
would bookmark an unrelated session). `bookmark ls` and `bookmark id` read only `bookmarks.json`, which is why `cwd` and
`session_started_at` are copied into each bookmark when it is written. `tmux` (pane id,
session, window) is recorded the same way when the session is running inside tmux:
`live_tty` takes the terminal from the monitor store (or `current_tty` under `--current`)
and `tmux_place_for_tty` matches it against `tmux list-panes -a`. A later `set` that finds
no pane keeps the recorded one. `scripts/shell/cckit-bookmark.zsh` reads it from
`ls --json` to resume a stopped session back in that pane. The one thing `ls`
adds on top is the age column (`3h ago`, when the session was last talked to): `Activity`
walks `~/.claude/projects` for the listed ids' transcripts and reads each one's last turn
timestamp from the file's tail (`loader::last_turn_at`, 64 KiB chunks backwards, in
parallel), so the cost scales with the bookmarks, not the corpus. Do not use the mtime
instead: Claude Code rewrites trailer lines (`pr-link`, `worktree-state`, `atis-latch`)
long after the last turn, so a day-old session carries this morning's mtime. A session
with no transcript there (a Codex thread, a pruned file) shows `-`; `--json` carries it as
`last_active_at`. Under color the label is shaded by `AgeBand` (2h / 8h / 24h / 3d / 7d:
bright green, green, yellow, plain, dim, grey) so the live sessions stand out; an unknown
age is grey like the oldest, never plain, since plain would read as "a couple of days". `lookup` casts
three nets in order (name substring, tag, id prefix) and the first that catches anything
decides; name beats tag because a tag is the broader net and would turn a unique answer
ambiguous. Several matches are never narrowed to one: `bookmark id` is built for `$(...)`,
where resuming the wrong session silently is worse than failing. `upsert` returns what it
displaced so `set` can print `renamed … from … to …`, which is what makes a `--current`
fired in the wrong terminal visible. `set` replaces the whole bookmark, so `edit_tags`
(`bookmark tag`) exists for adding or dropping one tag without retyping the name; it
reports tags that were already set or were not there to remove, and refuses an edit that
would leave a nameless bookmark with no tags (`rm` is how you delete one). `update`
(`BookmarkStore::update`) is `set` without retyping: a name replaces, tags are added,
and a cwd or tmux pane found for a running session replaces the recorded one while a
missing one keeps it (`--cwd` records a directory explicitly and wins over the found one;
it must exist and is stored absolute, symlinks unresolved); it only edits an existing
bookmark and leaves `hidden` alone, which is also why
no id means `--current` there (unlike `set`, where guessing would create a bookmark). `hide` /
`unhide` set `hidden`, a reversible `rm`: a hidden bookmark stays in the file (the field is
omitted while false, so older files read unchanged) but `lookup` skips it in every net,
`attach_bookmarks` does not attach it, and `ls` leaves it out unless `--all`, where it is
marked `(hidden)`. `ls` reports how many it left out, counted after `--tag`/`--here`, so a
hidden bookmark never looks deleted. `hide`/`unhide` resolve the prefix against every
bookmark so `unhide` can reach what `ls` no longer shows; `set` writes a fresh, visible
bookmark. The listing
ends with the store path so an empty result is not mistaken for cckit reading a different
file. `--here` filters with `is_under`, which compares path segments rather than text so
a worktree beside the repo (`proj-wt` next to `proj`) is not swept in; `--group-by`
buckets with `group_by_path` / `group_by_tag`, both of which sort newest-first themselves
rather than trusting the caller order, by the same key as the flat list: bookmark time by
default, or the `Activity` time under `--recent`, with transcript-less sessions
last. A bookmark appears under every tag it carries
(collapsing it would make `#design` fail to find something tagged `#design`), so the
grouped footer counts rows, not bookmarks. Under `--group-by path` the rows drop the cwd
column because the heading already carries it, and `--json` stays flat under every
grouping so consumers do not track a shape that moves with a display flag.

`monitor ls` answers "which projects run background monitors, how often, and when last": it reads the
`Monitor` tool_use blocks out of the same transcripts, groups them by working directory then by the
description they were launched with, and prints one line per monitor (last launch, relative age,
launch count, description). `--days N` sizes the window (default 90, `0` = full history), `--filter`
keeps only monitors whose description or command matches, and `--json` emits a flat array carrying
the last command and session id. Projects whose directory is gone (a removed git worktree, usually)
are dropped, with the count reported in the summary line; `--include-missing` keeps them, marked
`(gone)`, and `cwd_exists` carries the same fact in `--json`. This is launch history, not liveness: a `persistent: false` launch
expires after its timeout and a monitor stopped with `TaskStop` leaves the same trace as one still
streaming, so only the process table can confirm a monitor is still running.

`--alive` adds that process-table check. Claude Code starts every background task as
`zsh -c source <shell snapshot> … && eval '<command>' < /dev/null && …`, so `task_command` recovers
the launched command from the wrapper `ps` reports and matches it against the commands each monitor
was launched with (the whole set, since a relaunch carries a new session id inside the command). A
matched row is marked `●` inside the existing indent, so checked and unchecked runs stay aligned;
`alive` is `None`/`null` when nobody looked and `Some(0)`/`0` when the check found nothing. MCP
servers are children of the same `claude` process but skip the wrapper, so they never match.
Processes whose command no listed monitor claims are printed under `running but not listed above:`
(on stderr under `--json`) when the transcripts recorded them as a monitor launch, which keeps a
running monitor from disappearing just because `--days`, `--filter` or a gone directory excluded
its launch. The gone-directory drop happens before the liveness check for exactly that reason.

**Usage module** (`src/usage.rs`): `cckit usage` answers "how much of each tool's plan quota
is used and left", read fresh on every run (no cache and no timer, by decision for now).
Claude comes from `claude -p /usage`, answered locally with no model call; its result is
prose (`--json-schema` and arguments change nothing), so `parse_claude_line` matches
`<name>: N% used · resets <text>` strictly and an answer with no such line is an error, not
an empty list. Its reset wording has no year, so `parse_claude_reset` takes the first year
that does not put it well in the past, and a wording it cannot read is printed as is rather
than dropped. Hooks are disabled for that call so it never appears as a session.
Antigravity comes from `agy -p /usage --output-format json`, also with no model call. Codex
comes from the newest `rate_limits` record in the rollouts: the newest file is not enough,
because only some rollouts carry a record and a resumed session gives an old file a new
mtime, so `latest_codex_record` compares record timestamps and stops once a file's mtime
predates the best one. The record only moves while Codex runs, so its age is printed, and a
window whose reset has passed says so instead of implying the figure is current. Grok is
pending: its account allowance is only in the TUI's `/usage` (`grok usage <id>` is per-session
tokens and cost), so it is reported as unavailable.

**Monitor module** (`src/monitor/`): Session tracking and UI components.

| File | Role |
|------|------|
| `session.rs` | `Session`, `SessionStatus`, `SessionStore` data models |
| `storage.rs` | File-based storage with `fs2` file locking, atomic writes (tmp + rename) |
| `snapshot.rs` | `session snapshot` / `session restore`: record which session runs in which tmux pane and which Ghostty tab shows which tmux session, and put both back after a reboot |
| `suspend.rs` | `session suspend` / `session resume`: end a Claude Code process while keeping the session on the list (`suspended.json`), and start it again in its tmux pane |
| `hook.rs` | Hook event handler for Claude Code, Codex, Antigravity and Grok (reads stdin JSON) |
| `setup.rs` | Install/uninstall hooks in `~/.claude/settings.json`, `~/.codex/hooks.json` or `~/.gemini/config/hooks.json` |
| `window.rs` | macOS NSWindow session monitor app via objc2 (`run_app`) |
| `window_hover.rs` | Hover popover hit-testing and transcript preview extraction |
| `notification.rs` | macOS custom notification window via objc2 |
| `focus.rs` | Ghostty tab focus via the Accessibility API, or AppleScript when that API is refused (a command inside tmux has no Accessibility permission) |
| `theme.rs` | Agent type colors, status colors, context gauge, inactivity fade, animations |
| `display.rs` | Shared display helpers (relative time, elapsed, session count formatting) |
| `paths.rs` | Data directory path resolution |

**Data flow**: Claude Code / Codex / Antigravity / Grok hooks → `cckit session hook` (stdin JSON) → `storage.rs` (sessions.json with file lock) → the window app reads and displays.

**Codex TUI terminal**: since Codex 0.159 the TUI hands its turns to a shared
`codex app-server --managed-daemon`, so hooks run under a process with no terminal and
`get_current_tty` yields `unknown`, which greys the row out as unfocusable. When the
transcript's `session_meta` says `originator: "codex-tui"`, `find_codex_tui_tty` looks for
a `codex` process on a terminal whose cwd (via `lsof`) is the session's, and uses its TTY
only when exactly one matches. Codex Desktop threads (other originators) stay `unknown`.
Once a real TTY is found, `apply_event` drops the session's earlier `:unknown` entry.

**Grok hooks**: nothing is installed for grok. Its Claude Code compatibility mode reads
`~/.claude/settings.json`, so cckit's existing hooks already fire. grok sends every field
under **both** spellings (`sessionId` and `session_id`, `toolName` and `tool_name`,
`transcriptPath` and `transcript_path`), which is why those camelCase keys are separate
`*_camel` fields folded in by `normalize` rather than serde aliases: an alias makes serde
reject the whole payload with "duplicate field". `hook_event_name` carries Claude's
PascalCase value, so dispatch is unchanged. The one key without a twin is `hookEventName`
(grok's own `"pre_tool_use"` spelling); its presence is how `normalize` tells a grok
session from a Claude Code one arriving through the same hooks. The payload has no model
id, so `normalize` records `"grok"` and `handle_hook` then upgrades it from
`summary.json`'s `current_model_id`, which sits beside the transcript the payload points
at (`~/.grok/sessions/<url-encoded cwd>/<session id>/`). Re-read on every event so a
mid-session model switch is picked up. No context gauge: grok's transcript does not carry
the token counts `read_context_usage` looks for.

**Antigravity (`agy`) hooks**: a session only appears once it makes its first model call,
because Antigravity has no `SessionStart` event and every installed hook fires at or after
`PreInvocation`; launching `agy` and leaving it idle shows nothing. Beyond that, the third
tool differs from the other two in four ways, all
handled in `hook.rs`. Its payload is camelCase protojson (`conversationId`, `modelName`,
`transcriptPath`, `workspacePaths`, nested `toolCall`), which `HookInput` absorbs through
serde aliases plus `normalize`. The payload carries no event name, so the hooks pass it as
`cckit session hook --event <NAME>`; that flag's presence also marks the Antigravity path,
which must print `{}` on stdout because a silent hook is read as a refusal. `workspacePaths`
is empty under `agy -p` (print mode) and must not overwrite a known cwd. Finally, **no
`PreToolUse` hook is installed**: that event demands a permission decision
(`allow`/`deny`/`ask`/`force_ask`) and treats no answer as `deny`, so a monitor there would
either rubber-stamp or block every tool call. `PostToolUse` therefore names and counts the
call itself, but only when `tool_started_at` is unset, which keeps Claude Code's two hooks
per call from counting it twice. Prompt counting uses the invocation that follows a `Stop`,
since Antigravity calls the model several times per turn. Hooks live in
`~/.gemini/config/hooks.json` under the name `cckit` (`install_agy_entry` replaces that
entry wholesale and leaves other named hooks alone); a project's `.agents/hooks.json` is
not read by the CLI.

**Subagent detection** (`Session::is_subagent`): a session is a subagent when its transcript path contains `/subagents/` or a subagent name has already been extracted. Failing both, the counters decide: `prompt_count == 0 && tool_count > 0` counts as a subagent when the model is a Claude model or not yet recorded. Non-Claude models (Codex) are excluded from this heuristic. Agent names are extracted from the transcript's `agentName` field. The counter heuristic also matches a main session whose record was dropped and recreated by a tool call, until its next prompt, so `bookmark --current` (`current_session`) skips subagents only when something else is on the terminal and otherwise takes the newest record there.

**Stale session cleanup**: `load_sessions()` in window.rs calls `sync_sessions()` to remove sessions whose TTY is gone or process has exited. For `tty=unknown` sessions (Codex Desktop), PID liveness is checked via `kill -0`.

**Reboot restore** (`session snapshot` / `session restore`): tmux-resurrect rebuilds sessions,
windows, panes and directories but not which AI session each pane ran (a plain `claude` leaves
no id in its save file), and Ghostty's `window-save-state` brings tabs back as bare shells.
`snapshot` is meant for resurrect's `@resurrect-hook-post-save-all`, so both describe the same
moment. Per terminal it takes the newest live record from `sessions.json` (a main session over
a subagent, else the newest, as `--current` does) and places it by tmux session, window index
and pane index, since pane ids are renumbered by a new server. Only Claude Code and Codex are
recorded (`transcript_path` under `.claude/` or `.codex/`); grok and agy have no resume by id
to type. Tabs are recorded by name override, tied to a session by the tab's foreground pid
being a `tmux list-clients` client pid; a tab without an override, or sharing its name, is not
recorded. Ghostty's `tty` property errors in 1.4.0, hence the pid. Snapshots go to
`<data_dir>/tmux-snapshots/<timestamp>.json`, the newest 20 kept, and an empty one is not
written so a save right after the reboot does not bury the one worth restoring.
`restore` is dry-run unless `--execute` and prints one line per tab and pane with the decision.
It types `tmux attach -t '=<session>'` into a restored tab (never opens one) and
`cd <cwd> && claude --resume <id>` (or `codex resume <id>`) into a pane, `--interval` seconds
apart, only where the foreground is a shell. A window is found by index and name, then by name
alone (it moved), then by index alone (auto-renamed), and panes are handed out in that order
across the whole snapshot so an index-only guess never takes a pane another record finds by
name. A session whose record was updated after
the snapshot and is not stale counts as already running and is skipped. `restore` has no short
alias on purpose, like `install`/`uninstall`.

**Suspend** (`session suspend` / `session resume`, window Cmd+S and `⏎`): ends an idle Claude
Code process with SIGTERM (verified to exit in about a second, leave the pane at a shell
prompt, and come back under the same id with `claude --resume`) while the session stays on
the window's list. The process's record leaves `sessions.json` (its `SessionEnd` hook, then
`sync_sessions`), and `is_stale` is not taught to spare it, because snapshot, restore and the
terminal lookups behind `bookmark --current` would then count a dead session as running.
Suspended sessions live in `<data_dir>/suspended.json` instead, each a copy of the record
plus the pane it ran in. The recorded `pid` is filled once and never refreshed, so before
signalling, `ps` must show `claude` on the session's terminal; a subagent, a terminal-less
or non-Claude session is refused (Codex is left out because its hooks may record the shared
app-server daemon), and so is a turn in progress unless `--force`, which the window never
passes. The entry is written before the signal and removed again when the process has not
exited after 10 seconds; nothing sends SIGKILL. Resume tries the recorded pane id first: the
window name was usually auto-renamed to `claude` while it ran and reads `zsh` afterwards, so
matching by name could pick another window still called `claude`. When the id is gone (a new
tmux server), `decide` first takes the current name of the window at the recorded index and
then lets `snapshot::plan` find the pane as `restore` does, so the index wins over a window
that reads `claude` again. An entry is dropped as soon as `sessions.json` has a newer record
for its id (`entries_beside`, used by the window, `session ls` and `resume`), so a session
resumed by hand or by `cckit-bookmark-resume` leaves the list too; `resume` itself does not
delete it, so a resume that fails to start loses nothing. For the same rule, `suspended_at`
is stamped again once the process has exited, since a hook firing during the wait would
otherwise read as the session running again. The window shows entries as stopped rows
prefixed `⏸`; Cmd+D on one forgets it. Both row actions take Cmd (plain `s` and `d`
were one stray key away from ending a process or dropping a row). Flags the session was
started with are not carried over: re-running the original command line could resend a
prompt given as an argument.

## Key Conventions

- **CI**: GitHub Actions runs `cargo test`, `cargo clippy -- -D warnings`, `cargo fmt --check` on all branches. Release workflow triggers on `v*` tags.
- **Rust edition 2024**, targets macOS primarily (conditional deps for macOS-only features)
- **Version**: embedded via `build.rs` running `git describe --always --dirty`
- **Data directory**: `~/Library/Application Support/cckit/` (macOS) or `~/.local/share/cckit/` (Linux)
- **Config**: reads `~/.claude.json` for project list, `~/.claude/settings.json` for Claude Code hooks, `~/.codex/hooks.json` for Codex hooks, `~/.gemini/config/hooks.json` for Antigravity hooks
- Config: `./config.toml`, `~/.config/cckit/config.toml`, or the platform config dir (read by `load_cckit_config`; first found wins, no merging). Key: `disable_paths` (project paths `ls` skips; glob or prefix, leading `~/` expands)
- Uses `serde_json` with `preserve_order` feature for JSON field ordering
