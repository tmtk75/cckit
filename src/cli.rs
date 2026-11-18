use crate::monitor;
use clap::{Parser, Subcommand};
use colored::Colorize;
use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::process::Command;

const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), " (", env!("GIT_DESCRIBE"), ")");

#[derive(Parser)]
#[command(name = "cckit")]
#[command(version = VERSION)]
#[command(about = "Claude Code Kit - A toolkit for Claude Code")]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// List Claude Code projects with their skills, agents, and MCP servers
    #[command(visible_alias = "l")]
    Ls {
        #[arg(
            short,
            long,
            help = "Show all projects (including those without skills/agents)"
        )]
        all: bool,

        #[arg(long, help = "Filter projects by path pattern")]
        path_filter: Option<String>,

        #[arg(short, long, help = "Show duplicate projects (same git remote)")]
        duplicates: bool,

        #[arg(long, help = "Hide skills")]
        no_skills: bool,

        #[arg(long, help = "Hide agents")]
        no_agents: bool,

        #[arg(long, help = "Hide MCP servers")]
        no_mcp: bool,

        #[arg(long, help = "Hide commands")]
        no_commands: bool,

        #[arg(long, help = "Filter projects by MCP server name pattern")]
        mcp_filter: Option<String>,

        #[arg(long, help = "Filter projects by skill name pattern")]
        skill_filter: Option<String>,
    },

    /// Remove non-existent project paths from ~/.claude.json
    Prune {
        #[arg(long, help = "Actually remove paths (default is dry-run)")]
        execute: bool,

        #[arg(long, help = "Skip creating backup file")]
        no_backup: bool,
    },

    /// Manage Claude Code sessions
    #[command(visible_alias = "s")]
    Session {
        #[command(subcommand)]
        command: Option<SessionCommands>,
    },

    /// Inspect background Monitor tasks launched by past sessions
    #[command(visible_alias = "mon")]
    Monitor {
        #[command(subcommand)]
        command: Option<MonitorCommands>,
    },

    /// Show how much of each AI tool's plan quota is used and left
    #[command(visible_alias = "u")]
    Usage {
        #[arg(long, help = "Output as JSON")]
        json: bool,
    },

    /// Show ~/.claude.json contents in a readable format
    Config {
        /// Key path to inspect (e.g., "projects", "tipsHistory")
        key: Option<String>,

        /// Show raw JSON output (pretty-printed)
        #[arg(long)]
        raw: bool,
    },

    /// Manage skills across projects
    #[command(visible_alias = "sk")]
    Skill {
        #[command(subcommand)]
        command: SkillCommands,
    },

    /// Manage MCP servers across projects
    #[command(visible_alias = "mc")]
    Mcp {
        #[command(subcommand)]
        command: McpCommands,
    },

    /// Manage agents across projects
    #[command(visible_alias = "a")]
    Agent {
        #[command(subcommand)]
        command: AgentCommands,
    },

    /// Inspect and validate a custom plugin marketplace
    #[command(visible_alias = "mk")]
    Marketplace {
        #[command(subcommand)]
        command: MarketplaceCommands,
    },

    /// Show cckit status and file paths
    Status,

    /// Check cckit configuration health
    Doctor,

    /// Analyze skills, MCP servers, and plugins for cleanup opportunities
    TidyUp {
        #[arg(long, help = "Run only skill-related checks")]
        skills_only: bool,

        #[arg(long, help = "Run only MCP-related checks")]
        mcp_only: bool,

        #[arg(long, help = "Show context budget summary only")]
        budget_only: bool,
    },

    /// List permissions (allow/deny) from settings files
    Permissions {
        #[arg(short, long, help = "Filter entries by pattern (substring match)")]
        filter: Option<String>,

        #[arg(long, help = "Show only risky allow patterns with warnings")]
        audit: bool,

        #[arg(
            long,
            help = "Remove risky allow patterns (requires --audit, dry-run by default)"
        )]
        clean: bool,

        #[arg(long, help = "Actually remove patterns (use with --clean)")]
        execute: bool,
    },

    /// Run the session window app (macOS only)
    App,

    /// Send a macOS notification (macOS only)
    Notify {
        /// Notification title
        #[arg(short, long, default_value = "cckit")]
        title: String,

        /// Notification subtitle
        #[arg(short, long)]
        subtitle: Option<String>,

        /// Notification message/body (reads from stdin if not provided)
        #[arg(short, long)]
        message: Option<String>,

        /// Sound name (e.g., "Purr", "default", "Ping")
        #[arg(long)]
        sound: Option<String>,

        /// Display duration in milliseconds
        #[arg(short, long, default_value = "3000")]
        duration: u64,

        /// Window width in pixels
        #[arg(short, long, default_value = "320")]
        width: f64,

        /// Window height in pixels
        #[arg(long)]
        height: Option<f64>,

        /// Window position: left-top, center-top, right-top, left-center, center-center, right-center, left-bottom, center-bottom, right-bottom, menubar (or: lt, ct, rt, lc, cc, rc, lb, cb, rb, mb)
        #[arg(short, long, default_value = "mb")]
        position: String,

        /// Margin from screen edge in pixels (default: 8)
        #[arg(long)]
        margin: Option<f64>,

        /// Window opacity 0.0-1.0 (default: 0.87)
        #[arg(long)]
        opacity: Option<f64>,

        /// Background color as hex (default: #333)
        #[arg(long, default_value = "#333")]
        bgcolor: String,
    },
}

#[derive(Subcommand)]
enum SessionCommands {
    /// List active sessions as text
    #[command(visible_alias = "l")]
    Ls,

    /// Search past Claude Code sessions by user-message text (AND terms).
    #[command(visible_alias = "s")]
    Search {
        /// Search terms (AND-matched; retried as one fuzzy query when nothing matches)
        #[arg(num_args = 1..)]
        terms: Vec<String>,

        /// Maximum number of results to display
        #[arg(long, default_value = "20")]
        limit: usize,

        /// Emit results as JSON
        #[arg(long)]
        json: bool,

        /// Report no matches instead of retrying fuzzily when the exact search finds nothing
        #[arg(long)]
        exact: bool,
    },

    /// List past sessions from the last N days, grouped by project and git branch.
    /// One line per session: time range, turn count, full session id, first and last user phrase.
    #[command(visible_alias = "r")]
    Recent {
        /// Size of the lookback window in days
        #[arg(long, default_value = "7")]
        days: i64,

        /// Maximum number of sessions to list (0 = no cap)
        #[arg(long, default_value = "0")]
        limit: usize,

        /// Emit results as a flat JSON array
        #[arg(long)]
        json: bool,
    },

    /// Bookmark a session with a name and tags so it can be found again later.
    #[command(after_help = "\
Find the session first with `cckit session search`, then bookmark it by its id (a leading
fragment is enough). Bookmarks are stored separately from the live session list, so they
survive the session ending. `session recent` and `session search` show them, and
`session search` matches them as well as the transcript text.")]
    #[command(visible_alias = "b")]
    Bookmark {
        #[command(subcommand)]
        command: BookmarkCommands,
    },

    /// Handle hook events from Claude Code, Codex or Antigravity (internal use)
    Hook {
        #[arg(
            long,
            value_name = "NAME",
            help = "Lifecycle event name, for tools that leave it out of the payload (Antigravity)"
        )]
        event: Option<String>,
    },

    /// Configure hooks (Claude Code by default, --codex for Codex)
    Install {
        #[arg(long, help = "Force reconfigure all hooks")]
        force: bool,
        #[arg(long, help = "Install hooks for OpenAI Codex (~/.codex/hooks.json)")]
        codex: bool,
        #[arg(
            long,
            help = "Install hooks for Antigravity (~/.gemini/config/hooks.json)"
        )]
        agy: bool,
    },

    /// Show hook configuration status
    Status,

    /// Remove cckit hooks (Claude Code by default, --codex for Codex)
    Uninstall {
        #[arg(long, help = "Uninstall hooks for OpenAI Codex")]
        codex: bool,
        #[arg(long, help = "Uninstall hooks for Antigravity")]
        agy: bool,
    },

    /// Sync sessions.json with actual state (remove stale sessions)
    Sync {
        #[arg(long, help = "Actually remove stale sessions (default is dry-run)")]
        execute: bool,
    },

    /// Record which AI session runs in which tmux pane, for `session restore` after a reboot
    #[command(after_help = "\
Meant to run from tmux-resurrect's post-save hook, so the record and resurrect's layout
describe the same moment:

  set -g @resurrect-hook-post-save-all '/absolute/path/to/cckit session snapshot >/dev/null'

Claude Code and Codex sessions are recorded by tmux session, window index and pane index.
An empty result is not written, so a save taken after a reboot, before anything was
restored, leaves the snapshot worth restoring in place. The newest 20 are kept.")]
    Snapshot,

    /// Resume the sessions of the last `session snapshot` in their tmux panes (dry-run by default)
    #[command(after_help = "\
Run it after tmux-resurrect has rebuilt the layout. Each session is resumed with
`claude --resume <id>` or `codex resume <id>` typed into the pane it ran in, only when
that pane sits at a shell prompt. A session already running again is skipped.")]
    Restore {
        #[arg(
            long,
            help = "Type the resume commands into the panes (default is dry-run)"
        )]
        execute: bool,
        #[arg(
            long,
            value_name = "FILE",
            help = "Snapshot file to restore from (default: the newest)"
        )]
        from: Option<std::path::PathBuf>,
        #[arg(
            long,
            value_name = "SECS",
            default_value = "3",
            help = "Seconds to wait between sessions, so they do not all start at once"
        )]
        interval: u64,
    },

    /// Focus a Ghostty tab by project name (macOS only)
    Focus {
        /// Project name to search for in tab titles
        project: String,
    },

    /// Dump Ghostty UI tree for debugging (macOS only)
    DumpUi,
}

/// What `bookmark ls --group-by` accepts. `p` and `t` keep `ls -g t` short.
#[derive(Copy, Clone, Debug, PartialEq, Eq, clap::ValueEnum)]
enum GroupByArg {
    #[value(alias = "p")]
    Path,
    #[value(alias = "t")]
    Tag,
}

impl From<GroupByArg> for crate::history::bookmark::GroupBy {
    fn from(arg: GroupByArg) -> Self {
        match arg {
            GroupByArg::Path => Self::Path,
            GroupByArg::Tag => Self::Tag,
        }
    }
}

#[derive(Subcommand)]
enum BookmarkCommands {
    /// Bookmark a session with a name and tags
    #[command(visible_alias = "s")]
    Set {
        /// Session id, or a leading fragment of one (omit with --current)
        session_id: Option<String>,

        /// What to call the session
        name: Option<String>,

        #[arg(short, long, help = "Bookmark the session running in this terminal")]
        current: bool,

        #[arg(
            long = "tag",
            value_name = "TAG",
            help = "Tag to attach (repeatable, or comma-separated)"
        )]
        tags: Vec<String>,
    },

    /// List bookmarked sessions, most recently bookmarked first (-r: most recently talked to)
    #[command(visible_alias = "l")]
    Ls {
        #[arg(
            long,
            value_name = "TAG",
            help = "Keep only bookmarks carrying this tag"
        )]
        tag: Option<String>,

        #[arg(
            long,
            help = "Keep only sessions that ran in this directory or below it"
        )]
        here: bool,

        #[arg(long, help = "Include hidden bookmarks, marked (hidden)")]
        all: bool,

        #[arg(
            short = 'g',
            long = "group-by",
            value_name = "WHAT",
            help = "Group the listing under headings: path (p) or tag (t)"
        )]
        group_by: Option<GroupByArg>,

        #[arg(
            short,
            long,
            help = "Order by when the session was last talked to, newest first"
        )]
        recent: bool,

        #[arg(long, help = "Emit results as a flat JSON array")]
        json: bool,
    },

    /// Print the session id of a bookmark, for use in `$(...)`
    #[command(after_help = "\
Prints only the id, so it can be substituted into another command:

  claude -w feat/auth --resume $(cckit session bookmark id auth)

The query matches a bookmark name, a tag, or a leading fragment of a session id, in that
order. Several matches print the candidates on stderr and exit 2 rather than guessing.")]
    #[command(visible_alias = "i")]
    Id {
        /// Part of a bookmark name, a tag, or a leading fragment of a session id
        query: String,
    },

    /// Update an existing bookmark: rename, add tags, refresh its tmux pane
    #[command(after_help = "\
Keeps whatever is not given: no name keeps the name, and --tag adds to the tags already
there (remove one with `bookmark tag --rm`). The tmux pane and working directory are
looked up again and replace the recorded ones when the session is running; otherwise the
recorded ones stay. --cwd records the working directory explicitly instead.

  cckit session bookmark update                 # this terminal's session: refresh the tmux pane
  cckit session bookmark update -c --tag infra  # add a tag
  cckit session bookmark update -c \"auth v2\"    # rename
  cckit session bookmark update -c --cwd ~/wt   # resume it from another checkout later")]
    #[command(visible_alias = "u")]
    Update {
        /// Session id, or a leading fragment of one (omit for the session in this terminal)
        session_id: Option<String>,

        /// New name; omit to keep the current one
        name: Option<String>,

        #[arg(short, long, help = "Update the session running in this terminal")]
        current: bool,

        #[arg(
            long = "tag",
            value_name = "TAG",
            help = "Tag to add (repeatable, or comma-separated)"
        )]
        tags: Vec<String>,

        #[arg(
            long,
            value_name = "DIR",
            help = "Record this working directory (an existing directory)"
        )]
        cwd: Option<std::path::PathBuf>,
    },

    /// Add or remove tags on an existing bookmark, leaving its name alone
    #[command(visible_alias = "t")]
    Tag {
        /// Session id, or a leading fragment of one
        session_id: String,

        /// Tags to add (or to remove with --rm)
        tags: Vec<String>,

        #[arg(long, help = "Remove the given tags instead of adding them")]
        rm: bool,
    },

    /// Remove the bookmark on a session
    Rm {
        /// Session id, or a leading fragment of one
        session_id: String,
    },

    /// Hide a bookmark without deleting it (undo with `unhide`)
    #[command(after_help = "\
A hidden bookmark stays in bookmarks.json but drops out of `bookmark ls`, `bookmark id`,
and the bookmark shown by `session recent` and `session search`. `bookmark ls --all`
lists it again, marked (hidden). Setting it again with `bookmark set` makes it visible.")]
    Hide {
        /// Session id, or a leading fragment of one
        session_id: String,
    },

    /// Make a hidden bookmark visible again
    Unhide {
        /// Session id, or a leading fragment of one
        session_id: String,
    },
}

#[derive(Subcommand)]
enum MonitorCommands {
    /// List the Monitor tasks launched in past sessions, grouped by project.
    /// One line per monitor: last launch, how long ago, launch count, description.
    #[command(after_help = "\
Launch history: without --alive a listed monitor is not necessarily still running. A
launch with persistent=false expires after its timeout, and one stopped with TaskStop
leaves the transcript looking the same as one still streaming. --alive cross-checks the
process table and marks the rows a process is actually running (\x1b[32m●\x1b[0m).")]
    #[command(visible_alias = "l")]
    Ls {
        /// Size of the lookback window in days (0 = full history)
        #[arg(long, default_value = "90")]
        days: i64,

        /// Keep only monitors whose description or command contains this text
        #[arg(long)]
        filter: Option<String>,

        /// Check the process table and mark the monitors running right now
        #[arg(long)]
        alive: bool,

        /// Keep projects whose directory no longer exists (marked "(gone)")
        #[arg(long)]
        include_missing: bool,

        /// Emit results as a flat JSON array
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum SkillCommands {
    /// List all skills with their origin
    #[command(after_help = "\
Origins:
  \x1b[32mpersonal\x1b[0m     skill-creator generated (author: personal in frontmatter)
  \x1b[94mmarketplace\x1b[0m  npx @anthropic/skills add (symlink to ~/.agents/skills/)
  \x1b[36minstalled\x1b[0m    standalone skill with .claude-plugin/plugin.json
  \x1b[35mplugin\x1b[0m       bundled inside an installed plugin
  \x1b[33m<author>\x1b[0m     author field value from frontmatter
  \x1b[2mno author\x1b[0m    no author field in frontmatter")]
    #[command(visible_alias = "l")]
    Ls {
        /// Focus on a specific project's skills (e.g. `.` for current dir). Excludes global/plugin skills.
        project_path: Option<String>,

        #[arg(short, long, help = "Filter skills by name pattern")]
        filter: Option<String>,

        #[arg(long, help = "Show only a specific scope (global, project, plugin)")]
        scope: Option<String>,

        #[arg(long, help = "Show only skills that exist in multiple projects")]
        dupes: bool,
    },

    /// Copy a skill from another project to the current project
    Copy {
        #[arg(short, long, help = "Filter skills by name pattern")]
        filter: Option<String>,

        #[arg(long, help = "Copy from a specific project path")]
        from: Option<String>,

        #[arg(short, long, help = "Skill name (skip interactive selection)")]
        name: Option<String>,

        #[arg(long, help = "Overwrite existing skill without confirmation")]
        force: bool,
    },

    /// Promote a project skill to user scope (~/.claude/skills/)
    Promote {
        #[arg(short, long, help = "Filter skills by name pattern")]
        filter: Option<String>,

        #[arg(short, long, help = "Skill name (skip interactive selection)")]
        name: Option<String>,

        #[arg(long, help = "Skip confirmation prompts")]
        force: bool,

        #[arg(long, help = "Show what would be done without making changes")]
        dry_run: bool,
    },

    /// Remove directory skills by moving them to trash (marketplace/plugin untouched)
    Remove {
        #[arg(short, long, help = "Filter skills by name pattern")]
        filter: Option<String>,

        #[arg(long, help = "Restrict to one scope: global or project")]
        scope: Option<String>,

        #[arg(
            long,
            help = "Actually move matched skills to trash (default is dry-run)"
        )]
        execute: bool,
    },

    /// Show skills not fired recently (mined from Claude Code transcripts)
    Stale {
        #[arg(long, default_value_t = 90, help = "Staleness threshold in days")]
        days: i64,

        #[arg(long, help = "Also list skills that fired within the threshold")]
        all: bool,

        #[arg(long, help = "Show each skill's description")]
        desc: bool,

        #[arg(long, help = "Output as JSON")]
        json: bool,
    },

    /// Validate a skill's SKILL.md for security concerns (e.g. embedded shell commands)
    #[command(after_help = "\
Examples:
  cckit skill validate                                             All installed skills
  cckit skill validate https://github.com/user/skill-repo          Full GitHub URL
  cckit skill validate https://github.com/user/repo/tree/main/dir  URL with path
  cckit skill validate user/skills/my-skill                        Short owner/repo/path
  cckit skill validate user/skills/                                List skills in repo
  cckit skill validate ./path/to/skill/                            Local skill directory")]
    Validate {
        /// GitHub URL, owner/repo[/path] shorthand, or local path. Omit to scan all installed skills.
        spec: Option<String>,

        #[arg(
            short,
            long,
            help = "Show detailed output (context lines, frontmatter)"
        )]
        verbose: bool,
    },
}

#[derive(Subcommand)]
enum McpCommands {
    /// List all MCP servers with their origin
    #[command(visible_alias = "l")]
    Ls {
        #[arg(short, long, help = "Filter MCP servers by name pattern")]
        filter: Option<String>,

        #[arg(long, help = "Show only a specific scope (global, plugin, project)")]
        scope: Option<String>,

        #[arg(long, help = "Show only servers that exist in multiple projects")]
        dupes: bool,
    },

    /// Show one MCP server's definitions, approvals, toggles and permissions
    #[command(after_help = "\
Examples:
  cckit mcp show context7            Exact name
  cckit mcp show zab                 Unique substring (lists candidates when ambiguous)
  cckit mcp show aws-mcp --json      Machine-readable; env/header values stay masked
  cckit mcp show aws-mcp --reveal    Print env and header values as written")]
    Show {
        /// MCP server name (exact, or a case-insensitive substring matching one name)
        name: String,

        #[arg(long, help = "Print as JSON")]
        json: bool,

        #[arg(long, help = "Print env and header values instead of masking them")]
        reveal: bool,
    },

    /// Remove MCP server definitions across scopes (project/user/global)
    Remove {
        #[arg(short, long, help = "Filter MCP servers by name pattern")]
        filter: Option<String>,

        #[arg(long, help = "Restrict to one scope: global, user, or project")]
        scope: Option<String>,

        #[arg(long, help = "Actually apply removals (default is dry-run)")]
        execute: bool,

        #[arg(long, help = "Skip creating .bak backups")]
        no_backup: bool,
    },

    /// Copy an MCP server config from another project
    Copy {
        #[arg(short, long, help = "Filter MCP servers by name pattern")]
        filter: Option<String>,

        #[arg(long, help = "Copy from a specific project path")]
        from: Option<String>,

        #[arg(short, long, help = "MCP server name (skip interactive selection)")]
        name: Option<String>,

        #[arg(long, help = "Overwrite existing MCP server without confirmation")]
        force: bool,
    },

    /// Remove stale MCP residue (orphaned approvals, empty .mcp.json) across projects
    Prune {
        #[arg(long, help = "Actually apply changes (default is dry-run)")]
        execute: bool,

        #[arg(long, help = "Skip creating .bak backups")]
        no_backup: bool,
    },
}

#[derive(Subcommand)]
enum AgentCommands {
    /// List all agents with their origin
    #[command(visible_alias = "l")]
    Ls {
        #[arg(short, long, help = "Filter agents by name pattern")]
        filter: Option<String>,

        #[arg(long, help = "Show only a specific scope (global, plugin, project)")]
        scope: Option<String>,

        #[arg(long, help = "Show only agents that exist in multiple projects")]
        dupes: bool,
    },

    /// Show how to remove/uninstall each agent
    HowToRemove {
        #[arg(short, long, help = "Filter agents by name pattern")]
        filter: Option<String>,
    },
}

#[derive(Subcommand)]
enum MarketplaceCommands {
    /// Show all plugins, skills, hooks, and MCP servers in a marketplace
    Summary {
        /// Path to the marketplace root directory
        path: String,
    },

    /// Validate marketplace plugin structure and consistency
    Doctor {
        /// Path to the marketplace root directory
        path: String,
    },
}

#[derive(Deserialize)]
struct ClaudeConfig {
    projects: Option<HashMap<String, serde_json::Value>>,
}

#[derive(Deserialize, Default)]
struct ClamonConfig {
    #[serde(default)]
    disable_paths: Vec<String>,
    /// Skill names (or globs) to hide from `skill stale`.
    #[serde(default)]
    skill_stale_exclude: Vec<String>,
    /// MCP server names (or globs) whose duplicates are intentional; hidden from
    /// duplicate warnings in `mcp ls` and `tidy-up`.
    #[serde(default)]
    mcp_dupes_exclude: Vec<String>,
}

#[derive(Deserialize)]
struct InstalledPlugins {
    plugins: HashMap<String, Vec<PluginInstall>>,
}

#[derive(Deserialize)]
struct PluginInstall {
    #[serde(rename = "installPath")]
    install_path: String,
    version: String,
}

#[derive(Debug)]
struct ProjectInfo {
    path: String,
    skills: Vec<SkillInfo>,
    agents: Vec<AgentInfo>,
    commands: Vec<CommandInfo>,
    plugins: Vec<PluginInfo>,
    mcp_servers: Vec<McpServerInfo>,
    exists: bool,
}

#[derive(Debug)]
struct McpServerInfo {
    name: String,
    server_type: String,
    command: Option<String>,
    source: String,
}

#[derive(Debug, Clone)]
struct SkillInfo {
    name: String,
    description: Option<String>,
}

#[derive(Debug)]
struct AgentInfo {
    name: String,
    description: Option<String>,
}

#[derive(Debug)]
struct CommandInfo {
    name: String,
    description: Option<String>,
}

#[derive(Debug)]
struct PluginInfo {
    name: String,
    version: String,
    skills: Vec<SkillInfo>,
    agents: Vec<AgentInfo>,
}

pub(crate) fn parse_frontmatter(content: &str) -> (Option<String>, Option<String>) {
    let content = content.trim();
    if !content.starts_with("---") {
        return (None, None);
    }

    let parts: Vec<&str> = content.splitn(3, "---").collect();
    if parts.len() < 3 {
        return (None, None);
    }

    let frontmatter = parts[1].trim();

    #[derive(serde::Deserialize)]
    struct Fm {
        name: Option<String>,
        description: Option<String>,
    }

    match serde_yaml::from_str::<Fm>(frontmatter) {
        Ok(fm) => (fm.name, fm.description),
        Err(_) => (None, None),
    }
}

fn scan_skills(dir: &Path) -> Vec<SkillInfo> {
    scan_skills_with_paths(dir)
        .into_iter()
        .map(|skill| skill.info)
        .collect()
}

#[derive(Debug, Clone)]
struct SkillSource {
    project_display: String,
    skill_dir: std::path::PathBuf,
    dir_name: String,
    info: SkillInfo,
}

fn scan_skills_with_paths(dir: &Path) -> Vec<SkillSource> {
    let skills_dir = dir.join("skills");
    let mut results = Vec::new();

    if !skills_dir.exists() {
        return results;
    }

    if let Ok(entries) = fs::read_dir(&skills_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let skill_file = path.join("SKILL.md");
                if skill_file.exists()
                    && let Ok(content) = fs::read_to_string(&skill_file)
                {
                    let (name, description) = parse_frontmatter(&content);
                    let dir_name = path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string();
                    let name = name.unwrap_or_else(|| dir_name.clone());
                    results.push(SkillSource {
                        project_display: String::new(),
                        skill_dir: path.clone(),
                        dir_name,
                        info: SkillInfo { name, description },
                    });
                }
            }
        }
    }
    results
}

fn collect_all_skills(from: Option<&str>) -> Vec<SkillSource> {
    let mut all_skills = Vec::new();
    let cwd = std::env::current_dir().ok();

    if let Some(project_path) = from {
        let claude_dir = Path::new(project_path).join(".claude");
        let display = shorten_path(project_path);
        for mut skill in scan_skills_with_paths(&claude_dir) {
            skill.project_display = display.clone();
            all_skills.push(skill);
        }
    } else {
        // Global ~/.claude
        let home = dirs::home_dir().expect("Could not find home directory");
        let global_claude = home.join(".claude");
        for mut skill in scan_skills_with_paths(&global_claude) {
            skill.project_display = "~/.claude (global)".to_string();
            all_skills.push(skill);
        }

        // All projects from ~/.claude.json
        if let Ok(config) = load_claude_config()
            && let Some(projects) = config.projects
        {
            for project_path in projects.keys() {
                let claude_dir = Path::new(project_path).join(".claude");
                let display = shorten_path(project_path);
                for mut skill in scan_skills_with_paths(&claude_dir) {
                    skill.project_display = display.clone();
                    all_skills.push(skill);
                }
            }
        }
    }

    // Exclude skills from the current project
    if let Some(ref cwd_path) = cwd {
        all_skills.retain(|s| !s.skill_dir.starts_with(cwd_path));
    }

    all_skills.sort_by(|a, b| a.info.name.cmp(&b.info.name));
    all_skills
}

fn has_fzf() -> bool {
    Command::new("fzf")
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok()
}

fn select_with_fzf<T, F>(
    items: &[T],
    filter: Option<&str>,
    header: &str,
    render: F,
) -> Option<usize>
where
    F: Fn(usize, &T) -> String,
{
    use std::io::Write;

    let lines: Vec<String> = items
        .iter()
        .enumerate()
        .map(|(i, item)| render(i, item))
        .collect();
    let input = lines.join("\n");

    let mut cmd = Command::new("fzf");
    cmd.args([
        "--header",
        header,
        "--delimiter",
        "\t",
        "--with-nth",
        "2..",
        "--no-multi",
        "--ansi",
    ]);
    if let Some(q) = filter {
        cmd.args(["--query", q]);
    }

    cmd.stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::inherit());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(_) => return None,
    };

    if let Some(ref mut stdin) = child.stdin {
        let _ = stdin.write_all(input.as_bytes());
    }
    drop(child.stdin.take());

    let output = match child.wait_with_output() {
        Ok(o) => o,
        Err(_) => return None,
    };

    if !output.status.success() {
        return None;
    }

    let selected = String::from_utf8_lossy(&output.stdout);
    let selected = selected.trim();
    if selected.is_empty() {
        return None;
    }

    // Extract the index from the first tab-delimited field
    selected
        .split('\t')
        .next()
        .and_then(|idx| idx.parse::<usize>().ok())
}

fn select_numbered<T, F>(
    items: &[T],
    empty_message: &str,
    count_label: &str,
    prompt: &str,
    render: F,
) -> Option<usize>
where
    F: Fn(usize, &T) -> String,
{
    use std::io::{self, BufRead, Write};

    if items.is_empty() {
        println!("{}", empty_message.yellow());
        return None;
    }

    println!(
        "{} {} found:\n",
        items.len().to_string().cyan(),
        count_label
    );
    for (i, item) in items.iter().enumerate() {
        println!("{}", render(i, item));
    }

    println!();
    print!("{}", prompt.bold());
    io::stdout().flush().ok();

    let stdin = io::stdin();
    let line = stdin.lock().lines().next()?.ok()?;
    let line = line.trim().to_string();

    if line == "q" || line == "Q" || line.is_empty() {
        return None;
    }

    let num: usize = match line.parse() {
        Ok(n) => n,
        Err(_) => {
            eprintln!("{}: invalid number: {}", "Error".red(), line);
            return None;
        }
    };

    if num == 0 || num > items.len() {
        eprintln!("{}: out of range: {}", "Error".red(), num);
        return None;
    }

    Some(num - 1)
}

struct SelectionConfig<'a> {
    filter: Option<&'a str>,
    fzf_header: &'a str,
    empty_message: &'a str,
    count_label: &'a str,
    prompt: &'a str,
}

fn select_from_list<T, FFzf, FNumbered>(
    items: &[T],
    config: SelectionConfig<'_>,
    fzf_render: FFzf,
    numbered_render: FNumbered,
) -> Option<usize>
where
    FFzf: Fn(usize, &T) -> String,
    FNumbered: Fn(usize, &T) -> String,
{
    if has_fzf() {
        select_with_fzf(items, config.filter, config.fzf_header, fzf_render)
    } else {
        select_numbered(
            items,
            config.empty_message,
            config.count_label,
            config.prompt,
            numbered_render,
        )
    }
}

fn select_skill(skills: &[SkillSource], filter: Option<&str>) -> Option<usize> {
    let max_name_len = skills.iter().map(|s| s.info.name.len()).max().unwrap_or(0);
    select_from_list(
        skills,
        SelectionConfig {
            filter,
            fzf_header: "Select a skill to copy (TAB to preview)",
            empty_message: "No skills found.",
            count_label: "skills",
            prompt: "Select skill number (or 'q' to quit): ",
        },
        |i, skill| {
            let desc = skill
                .info
                .description
                .as_ref()
                .map(|d| truncate_str(d, 60))
                .unwrap_or_default();
            format!(
                "{}\t{}\t[{}]\t{}",
                i, skill.info.name, skill.project_display, desc
            )
        },
        |i, skill| {
            let desc = skill
                .info
                .description
                .as_ref()
                .map(|d| format!(" - {}", truncate_str(d, 50).dimmed()))
                .unwrap_or_default();
            format!(
                "  {:>3}) {:<width$} {}{}",
                (i + 1).to_string().cyan(),
                skill.info.name.green(),
                format!("[{}]", skill.project_display).dimmed(),
                desc,
                width = max_name_len
            )
        },
    )
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<u64, Box<dyn std::error::Error>> {
    let mut copied = 0u64;
    fs::create_dir_all(dst)?;

    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());

        if file_type.is_dir() {
            copied += copy_dir_recursive(&src_path, &dst_path)?;
        } else {
            fs::copy(&src_path, &dst_path)?;
            copied += 1;
        }
    }
    Ok(copied)
}

fn detect_skill_origin(skill_dir: &Path) -> String {
    // Check if symlink (marketplace / npx skills add)
    if skill_dir.is_symlink() {
        if let Ok(target) = fs::read_link(skill_dir) {
            let target_str = target.to_string_lossy();
            if target_str.contains(".agents/skills") {
                return "marketplace".to_string();
            }
        }
        return "symlink".to_string();
    }

    // Check for .claude-plugin/plugin.json (standalone installed skill)
    if skill_dir.join(".claude-plugin/plugin.json").exists() {
        return "installed".to_string();
    }

    // Check frontmatter for author field
    let skill_file = skill_dir.join("SKILL.md");
    if let Ok(content) = fs::read_to_string(&skill_file)
        && content.starts_with("---")
    {
        let parts: Vec<&str> = content.splitn(3, "---").collect();
        if parts.len() >= 3 {
            let fm = parts[1];
            for line in fm.lines() {
                let line = line.trim();
                if let Some(value) = line.strip_prefix("author:") {
                    return value.trim().to_string();
                }
            }
        }
    }

    "no author".to_string()
}

/// Collision-free destination under `trash_dir` for a skill named `dir_name`.
/// `exists` is injected so the logic is testable without the filesystem.
fn trash_dest<F: Fn(&Path) -> bool>(
    trash_dir: &Path,
    dir_name: &str,
    exists: F,
) -> std::path::PathBuf {
    let first = trash_dir.join(dir_name);
    if !exists(&first) {
        return first;
    }
    let mut n = 2;
    loop {
        let candidate = trash_dir.join(format!("{}-{}", dir_name, n));
        if !exists(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

fn skill_ls_command(
    project_path: Option<String>,
    filter: Option<String>,
    scope: Option<String>,
    dupes: bool,
) {
    let home = dirs::home_dir().expect("Could not find home directory");
    let global_claude = home.join(".claude");

    if project_path.is_some() && scope.is_some() {
        eprintln!("error: [project-path] and --scope cannot be used together");
        std::process::exit(2);
    }

    // Resolve user-provided project path to canonical absolute path for matching.
    let focus_project: Option<std::path::PathBuf> = match project_path.as_deref() {
        Some(p) => match fs::canonicalize(p) {
            Ok(abs) => Some(abs),
            Err(e) => {
                eprintln!("error: cannot resolve path '{p}': {e}");
                std::process::exit(2);
            }
        },
        None => None,
    };

    struct SkillEntry {
        name: String,
        description: Option<String>,
        origin: String,
        scope: String,
    }

    let mut entries: Vec<SkillEntry> = Vec::new();

    // 1. Global user skills (~/.claude/skills/) — skipped when focusing on a project
    let global_skills_dir = global_claude.join("skills");
    if focus_project.is_none()
        && global_skills_dir.exists()
        && let Ok(dirs) = fs::read_dir(&global_skills_dir)
    {
        for entry in dirs.flatten() {
            let path = entry.path();
            // Resolve symlinks for is_dir check
            let is_dir = if path.is_symlink() {
                fs::metadata(&path).is_ok_and(|m| m.is_dir())
            } else {
                path.is_dir()
            };
            if !is_dir {
                continue;
            }
            let skill_file = path.join("SKILL.md");
            if !skill_file.exists() {
                continue;
            }
            if let Ok(content) = fs::read_to_string(&skill_file) {
                let (name, description) = parse_frontmatter(&content);
                let dir_name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string();
                let name = name.unwrap_or_else(|| dir_name.clone());
                let origin = detect_skill_origin(&path).to_string();
                entries.push(SkillEntry {
                    name,
                    description,
                    origin,
                    scope: "global".to_string(),
                });
            }
        }
    }

    // 2. Plugin skills — skipped when focusing on a project
    if focus_project.is_none() {
        let plugins = scan_plugins(&global_claude);
        for plugin in &plugins {
            for skill in &plugin.skills {
                entries.push(SkillEntry {
                    name: skill.name.clone(),
                    description: skill.description.clone(),
                    origin: "plugin".to_string(),
                    scope: format!("plugin:{}", plugin.name),
                });
            }
        }
    }

    // 3. Project skills
    // Deduplicate by (skill_name, content_hash) to handle submodules with identical content
    let mut seen_content: std::collections::HashSet<(String, u64)> =
        std::collections::HashSet::new();

    // When focusing on a specific project, scan only that directory (bypass claude config).
    // Otherwise, iterate all projects registered in ~/.claude.json.
    let project_keys: Vec<String> = if let Some(ref focus) = focus_project {
        vec![focus.to_string_lossy().into_owned()]
    } else {
        load_claude_config()
            .ok()
            .and_then(|c| c.projects)
            .map(|p| p.keys().cloned().collect())
            .unwrap_or_default()
    };

    {
        for project_path in &project_keys {
            let claude_dir = Path::new(project_path).join(".claude");
            if claude_dir.join("skills").exists() {
                for skill_source in scan_skills_with_paths(&claude_dir) {
                    let content_hash = fs::read_to_string(skill_source.skill_dir.join("SKILL.md"))
                        .map(|c| {
                            use std::hash::{Hash, Hasher};
                            let mut h = std::collections::hash_map::DefaultHasher::new();
                            c.hash(&mut h);
                            h.finish()
                        })
                        .unwrap_or(0);
                    let key = (skill_source.info.name.clone(), content_hash);
                    if seen_content.insert(key) {
                        let origin = detect_skill_origin(&skill_source.skill_dir);
                        entries.push(SkillEntry {
                            name: skill_source.info.name,
                            description: skill_source.info.description,
                            origin,
                            scope: format!("project:{}", shorten_path(project_path)),
                        });
                    }
                }
            }
        }
    }

    // Apply filters
    if let Some(ref f) = filter {
        entries.retain(|e| e.name.contains(f.as_str()));
    }
    if let Some(ref s) = scope {
        entries.retain(|e| e.scope.starts_with(s.as_str()));
    }

    if entries.is_empty() {
        println!("{}", "No skills found.".dimmed());
        return;
    }

    // Group by skill name
    let mut by_name: std::collections::BTreeMap<String, Vec<&SkillEntry>> =
        std::collections::BTreeMap::new();
    for entry in &entries {
        by_name.entry(entry.name.clone()).or_default().push(entry);
    }

    if dupes {
        by_name.retain(|_, locs| locs.len() > 1);
        if by_name.is_empty() {
            println!("{}", "No duplicate skills found.".dimmed());
            return;
        }
        println!(
            "{} skills in multiple projects\n",
            by_name.len().to_string().cyan()
        );
    } else {
        let unique_count = by_name.len();
        println!(
            "{} unique skills ({} total across projects)\n",
            unique_count.to_string().cyan(),
            entries.len().to_string().dimmed()
        );
    }

    let max_name = by_name.keys().map(|n| n.len()).max().unwrap_or(10).min(30);

    for (name, locations) in &by_name {
        let first = locations[0];
        let desc = first
            .description
            .as_deref()
            .map(|d| {
                let d = d.lines().next().unwrap_or(d);
                truncate_str(d, 60)
            })
            .unwrap_or_default();

        let origin_colored = match first.origin.as_str() {
            "personal" => format!("({})", first.origin).green(),
            "marketplace" => format!("({})", first.origin).bright_blue(),
            "installed" => format!("({})", first.origin).cyan(),
            "plugin" => format!("({})", first.origin).magenta(),
            "no author" => format!("({})", first.origin).dimmed(),
            _ => format!("({})", first.origin).yellow(),
        };

        if locations.len() == 1 {
            println!(
                "  {:<width$} {} {} {}",
                name.bright_cyan(),
                origin_colored,
                desc.dimmed(),
                format!("[{}]", first.scope).dimmed(),
                width = max_name,
            );
        } else {
            println!(
                "  {:<width$} {} {}",
                name.bright_cyan(),
                origin_colored,
                desc.dimmed(),
                width = max_name,
            );
            for loc in locations {
                println!("    {} {}", "↳".dimmed(), loc.scope.dimmed(),);
            }
        }
    }
}

#[derive(Debug)]
struct SkillRemoveTarget {
    name: String,
    origin: String,
    scope_label: String,
    dir: std::path::PathBuf,
}

/// Enumerate removable directory skills (global + project), excluding symlinks
/// (marketplace) and honoring disable_paths for projects.
fn collect_skill_remove_targets(scope: Option<&str>) -> Vec<SkillRemoveTarget> {
    let mut targets = Vec::new();
    let home = match dirs::home_dir() {
        Some(h) => h,
        None => return targets,
    };

    let want = |s: &str| scope.is_none_or(|sc| sc == s);
    // Dedup by directory path so a skill reachable as both "global" and the
    // home-as-project "project:~" is not listed (and moved) twice.
    let mut seen_dirs: std::collections::HashSet<std::path::PathBuf> =
        std::collections::HashSet::new();

    // global: ~/.claude/skills/<dir>
    if want("global") {
        let global_skills = home.join(".claude/skills");
        if let Ok(entries) = fs::read_dir(&global_skills) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_symlink() || !path.join("SKILL.md").exists() {
                    continue;
                }
                let origin = detect_skill_origin(&path);
                if origin == "marketplace" || origin == "symlink" {
                    continue;
                }
                if !seen_dirs.insert(path.clone()) {
                    continue;
                }
                let dir_name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string();
                let name = fs::read_to_string(path.join("SKILL.md"))
                    .ok()
                    .and_then(|c| parse_frontmatter(&c).0)
                    .unwrap_or_else(|| dir_name.clone());
                targets.push(SkillRemoveTarget {
                    name,
                    origin,
                    scope_label: "global".to_string(),
                    dir: path,
                });
            }
        }
    }

    // project: <proj>/.claude/skills/<dir>
    if want("project")
        && let Ok(config) = load_claude_config()
        && let Some(projects) = config.projects
    {
        let cckit_config = load_cckit_config();
        let mut seen: std::collections::HashSet<(String, u64)> = std::collections::HashSet::new();
        for project_path in projects.keys() {
            if is_path_disabled(project_path, &cckit_config.disable_paths) {
                continue;
            }
            let claude_dir = Path::new(project_path).join(".claude");
            if !claude_dir.join("skills").exists() {
                continue;
            }
            for src in scan_skills_with_paths(&claude_dir) {
                if src.skill_dir.is_symlink() {
                    continue;
                }
                let origin = detect_skill_origin(&src.skill_dir);
                if origin == "marketplace" || origin == "symlink" {
                    continue;
                }
                if !seen_dirs.insert(src.skill_dir.clone()) {
                    continue;
                }
                let content_hash = fs::read_to_string(src.skill_dir.join("SKILL.md"))
                    .map(|c| {
                        use std::hash::{Hash, Hasher};
                        let mut h = std::collections::hash_map::DefaultHasher::new();
                        c.hash(&mut h);
                        h.finish()
                    })
                    .unwrap_or(0);
                if !seen.insert((src.info.name.clone(), content_hash)) {
                    continue;
                }
                targets.push(SkillRemoveTarget {
                    name: src.info.name,
                    origin,
                    scope_label: format!("project:{}", shorten_path(project_path)),
                    dir: src.skill_dir,
                });
            }
        }
    }

    targets.sort_by(|a, b| a.name.cmp(&b.name).then(a.dir.cmp(&b.dir)));
    targets
}

fn skill_remove_command(filter: Option<String>, scope: Option<String>, execute: bool) {
    let mut targets = collect_skill_remove_targets(scope.as_deref());

    if let Some(ref f) = filter {
        let fl = f.to_lowercase();
        targets.retain(|t| t.name.to_lowercase().contains(&fl));
    }

    if targets.is_empty() {
        println!("{}", "No matching skills.".dimmed());
        return;
    }

    match &filter {
        Some(f) => println!(
            "{} skills match \"{}\" (will move to trash)\n",
            targets.len().to_string().cyan(),
            f
        ),
        None => println!(
            "{} skills (will move to trash)\n",
            targets.len().to_string().cyan()
        ),
    }

    for t in &targets {
        println!(
            "  {} {} {} {}",
            "-".dimmed(),
            t.name.bright_cyan(),
            format!("({})", t.origin).dimmed(),
            format!("[{}]", t.scope_label).dimmed()
        );
        println!("      {}", shorten_path(&t.dir.to_string_lossy()).dimmed());
    }
    println!();
    println!(
        "{}",
        "Note: marketplace (symlink) and plugin skills are not removed here.".dimmed()
    );
    println!(
        "{}",
        "      marketplace -> npx @anthropic/skills remove <name>;  plugin -> claude plugin uninstall <plugin>".dimmed()
    );

    if !execute {
        println!();
        println!("Run with {} to move them to trash.", "--execute".cyan());
        return;
    }

    let home = dirs::home_dir().unwrap_or_default();
    let trash_dir = dirs::data_local_dir()
        .unwrap_or_else(|| home.join(".local/share"))
        .join("cckit")
        .join("trash");
    if let Err(e) = fs::create_dir_all(&trash_dir) {
        eprintln!("{}: {}", "Could not create trash dir".red(), e);
        return;
    }

    let mut moved = 0usize;
    for t in &targets {
        let dir_name = t
            .dir
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let dest = trash_dest(&trash_dir, &dir_name, |p| p.exists());
        match fs::rename(&t.dir, &dest) {
            Ok(_) => moved += 1,
            Err(e) => eprintln!(
                "{} {}: {}",
                "Failed to move".red(),
                shorten_path(&t.dir.to_string_lossy()),
                e
            ),
        }
    }

    println!();
    println!(
        "{} moved {} skill(s) to {}.",
        "Done:".green(),
        moved,
        shorten_path(&trash_dir.to_string_lossy()).dimmed()
    );
}

/// Candidate invocation names that should match an installed skill: its directory name,
/// its frontmatter name, and (for namespaced invocations like `ns:foo`/`ns.foo`) the
/// trailing segment is matched separately at lookup time.
fn skill_match_keys(dir_name: &str, frontmatter_name: Option<&str>) -> Vec<String> {
    let mut keys = vec![dir_name.to_string()];
    if let Some(n) = frontmatter_name
        && n != dir_name
    {
        keys.push(n.to_string());
    }
    keys
}

/// The bare skill name from a possibly-namespaced invocation (`ns:foo` / `ns.foo` -> foo).
fn skill_name_tail(invocation: &str) -> &str {
    invocation.rsplit([':', '.']).next().unwrap_or(invocation)
}

/// Collapse origin into one of: self, external:marketplace, external:installed.
/// Only structural markers count as external (symlink to ~/.agents/skills, or a
/// `.claude-plugin/plugin.json`); everything else is treated as self-made. Plugin-bundled
/// skills are enumerated separately and never reach this path.
fn classify_skill_origin_label(skill_dir: &Path) -> String {
    match detect_skill_origin(skill_dir).as_str() {
        "marketplace" => "external:marketplace".to_string(),
        "installed" => "external:installed".to_string(),
        _ => "self".to_string(),
    }
}

/// Status of a skill given its last firing, "now", and the staleness threshold.
fn firing_status(
    last_fired: Option<chrono::DateTime<chrono::Utc>>,
    now: chrono::DateTime<chrono::Utc>,
    days: i64,
) -> &'static str {
    match last_fired {
        None => "never",
        Some(ts) => {
            if now.signed_duration_since(ts).num_days() > days {
                "stale"
            } else {
                "active"
            }
        }
    }
}

fn skill_stale_command(days: i64, all: bool, show_desc: bool, json: bool) {
    use crate::history::skill_usage::SkillFiring;

    let firings = crate::history::scan_skill_firings_with_progress();
    let now = chrono::Utc::now();

    // Enumerate installed directory skills (global + project), all origins, deduped.
    struct StaleRow {
        name: String,
        origin: String,
        status: &'static str,
        last_fired: Option<chrono::DateTime<chrono::Utc>>,
        count: u32,
        dir: std::path::PathBuf,
        description: Option<String>,
    }

    let lookup_firing = |keys: &[String]| -> Option<SkillFiring> {
        // Direct match on any key, or match a namespaced invocation by its tail.
        for (inv, f) in &firings {
            if keys.iter().any(|k| k == inv) || keys.iter().any(|k| k == skill_name_tail(inv)) {
                return Some(f.clone());
            }
        }
        None
    };

    let cckit_config = load_cckit_config();
    let mut rows: Vec<StaleRow> = Vec::new();
    let mut excluded = 0usize;
    let mut seen_dirs: std::collections::HashSet<std::path::PathBuf> =
        std::collections::HashSet::new();

    let mut consider = |dir: std::path::PathBuf| {
        if dir.is_symlink() || !dir.join("SKILL.md").exists() {
            return;
        }
        if !seen_dirs.insert(dir.clone()) {
            return;
        }
        let dir_name = dir
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let (fm_name, fm_desc) = fs::read_to_string(dir.join("SKILL.md"))
            .ok()
            .map(|c| parse_frontmatter(&c))
            .unwrap_or((None, None));
        let keys = skill_match_keys(&dir_name, fm_name.as_deref());
        if is_skill_excluded(&dir, &keys, &cckit_config.skill_stale_exclude) {
            excluded += 1;
            return;
        }
        let display_name = fm_name.unwrap_or_else(|| dir_name.clone());
        let origin = classify_skill_origin_label(&dir);
        let firing = lookup_firing(&keys);
        let last_fired = firing.as_ref().map(|f| f.last_fired);
        let count = firing.as_ref().map(|f| f.count).unwrap_or(0);
        let status = firing_status(last_fired, now, days);
        rows.push(StaleRow {
            name: display_name,
            origin,
            status,
            last_fired,
            count,
            dir,
            description: fm_desc,
        });
    };

    if let Some(home) = dirs::home_dir() {
        let global_skills = home.join(".claude/skills");
        if let Ok(entries) = fs::read_dir(&global_skills) {
            for entry in entries.flatten() {
                consider(entry.path());
            }
        }
    }
    if let Ok(config) = load_claude_config()
        && let Some(projects) = config.projects
    {
        for project_path in projects.keys() {
            if is_path_disabled(project_path, &cckit_config.disable_paths) {
                continue;
            }
            let skills_dir = Path::new(project_path).join(".claude/skills");
            if let Ok(entries) = fs::read_dir(&skills_dir) {
                for entry in entries.flatten() {
                    consider(entry.path());
                }
            }
        }
    }

    // Sort: never first, then by last_fired ascending (oldest first).
    rows.sort_by(|a, b| match (a.last_fired, b.last_fired) {
        (None, None) => a.name.cmp(&b.name),
        (None, Some(_)) => std::cmp::Ordering::Less,
        (Some(_), None) => std::cmp::Ordering::Greater,
        (Some(x), Some(y)) => x.cmp(&y),
    });

    let never = rows.iter().filter(|r| r.status == "never").count();
    let stale = rows.iter().filter(|r| r.status == "stale").count();
    let active = rows.iter().filter(|r| r.status == "active").count();

    if json {
        let arr: Vec<serde_json::Value> = rows
            .iter()
            .filter(|r| all || r.status != "active")
            .map(|r| {
                serde_json::json!({
                    "name": r.name,
                    "origin": r.origin,
                    "status": r.status,
                    "last_fired": r.last_fired.map(|t| t.to_rfc3339()),
                    "days_ago": r.last_fired.map(|t| now.signed_duration_since(t).num_days()),
                    "fire_count": r.count,
                    "dir": r.dir.to_string_lossy(),
                    "description": r.description,
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!(arr)).unwrap_or_default()
        );
        return;
    }

    println!(
        "{} (threshold: {}d)\n",
        format!("Skills not fired in {}+ days", days).bold(),
        days
    );

    let max_name = rows
        .iter()
        .filter(|r| all || r.status != "active")
        .map(|r| r.name.len())
        .max()
        .unwrap_or(10)
        .min(36);

    for r in rows.iter().filter(|r| all || r.status != "active") {
        let status_col = match r.status {
            "never" => "never".red(),
            "stale" => "stale".yellow(),
            _ => "active".green(),
        };
        let when = match r.last_fired {
            Some(t) => format!(
                "last: {} ({}d)",
                t.format("%Y-%m-%d"),
                now.signed_duration_since(t).num_days()
            ),
            None => String::new(),
        };
        let count = if r.count > 0 {
            format!("{}x", r.count)
        } else {
            String::new()
        };
        let desc = if show_desc {
            r.description
                .as_deref()
                .map(|d| format!("  {}", d.replace('\n', " ").trim()))
                .unwrap_or_default()
        } else {
            String::new()
        };
        println!(
            "  {:<7} {:<20} {:<width$}  {:<26} {:<5} {}{}",
            status_col,
            r.origin.dimmed(),
            r.name.bright_cyan(),
            when.dimmed(),
            count.dimmed(),
            shorten_path(&r.dir.to_string_lossy()).dimmed(),
            desc.dimmed(),
            width = max_name,
        );
    }

    println!();
    if all {
        println!(
            "Summary: {} never, {} stale, {} active.",
            never.to_string().red(),
            stale.to_string().yellow(),
            active.to_string().green(),
        );
    } else {
        println!(
            "Summary: {} never, {} stale, {} active (hidden; use --all).",
            never.to_string().red(),
            stale.to_string().yellow(),
            active,
        );
    }
    if excluded > 0 {
        println!(
            "{}",
            format!("{} excluded by skill_stale_exclude config.", excluded).dimmed()
        );
    }
    println!(
        "{}",
        "Note: \"never\" = no record in retained transcripts, not necessarily never used.".dimmed()
    );
}

fn agent_ls_command(filter: Option<String>, scope: Option<String>, dupes: bool) {
    let home = dirs::home_dir().expect("Could not find home directory");
    let global_claude = home.join(".claude");

    struct AgentEntry {
        name: String,
        description: Option<String>,
        scope: String,
    }

    let mut entries: Vec<AgentEntry> = Vec::new();

    // 1. Global agents (~/.claude/agents/)
    for agent in scan_agents(&global_claude) {
        entries.push(AgentEntry {
            name: agent.name,
            description: agent.description,
            scope: "global".to_string(),
        });
    }

    // 2. Plugin agents
    let plugins = scan_plugins(&global_claude);
    for plugin in &plugins {
        for agent in &plugin.agents {
            entries.push(AgentEntry {
                name: agent.name.clone(),
                description: agent.description.clone(),
                scope: format!("plugin:{}", plugin.name),
            });
        }
    }

    // 3. Project agents
    if let Ok(config) = load_claude_config()
        && let Some(projects) = config.projects
    {
        let mut seen: std::collections::HashSet<(String, String)> =
            std::collections::HashSet::new();
        for project_path in projects.keys() {
            let claude_dir = Path::new(project_path).join(".claude");
            if claude_dir.join("agents").exists() {
                for agent in scan_agents(&claude_dir) {
                    let key = (agent.name.clone(), shorten_path(project_path));
                    if seen.insert(key) {
                        entries.push(AgentEntry {
                            name: agent.name,
                            description: agent.description,
                            scope: format!("project:{}", shorten_path(project_path)),
                        });
                    }
                }
            }
        }
    }

    // Apply filters
    if let Some(ref f) = filter {
        let f_lower = f.to_lowercase();
        entries.retain(|e| e.name.to_lowercase().contains(&f_lower));
    }
    if let Some(ref s) = scope {
        entries.retain(|e| e.scope.starts_with(s.as_str()));
    }

    if entries.is_empty() {
        println!("{}", "No agents found.".dimmed());
        return;
    }

    // Group by name
    let mut by_name: std::collections::BTreeMap<String, Vec<&AgentEntry>> =
        std::collections::BTreeMap::new();
    for entry in &entries {
        by_name.entry(entry.name.clone()).or_default().push(entry);
    }

    if dupes {
        by_name.retain(|_, locs| locs.len() > 1);
        if by_name.is_empty() {
            println!("{}", "No duplicate agents found.".dimmed());
            return;
        }
        println!(
            "{} agents in multiple locations\n",
            by_name.len().to_string().cyan()
        );
    } else {
        println!(
            "{} unique agents ({} total across projects)\n",
            by_name.len().to_string().cyan(),
            entries.len().to_string().dimmed()
        );
    }

    let max_name = by_name.keys().map(|n| n.len()).max().unwrap_or(10).min(30);

    for (name, locations) in &by_name {
        let first = locations[0];
        let desc = first
            .description
            .as_deref()
            .map(|d| truncate_str(d.lines().next().unwrap_or(d), 50))
            .unwrap_or_default();

        if locations.len() == 1 {
            println!(
                "  {:<width$} {} {}",
                name.bright_cyan(),
                desc.dimmed(),
                format!("[{}]", first.scope).dimmed(),
                width = max_name,
            );
        } else {
            println!(
                "  {:<width$} {}",
                name.bright_cyan(),
                desc.dimmed(),
                width = max_name,
            );
            for loc in locations {
                println!("    {} {}", "↳".dimmed(), loc.scope.dimmed());
            }
        }
    }
}

fn agent_how_to_remove_command(filter: Option<String>) {
    let home = dirs::home_dir().expect("Could not find home directory");
    let global_claude = home.join(".claude");

    struct AgentRemoveEntry {
        name: String,
        scope: String,
        installed_via: Option<String>,
        command: String,
    }

    let mut entries: Vec<AgentRemoveEntry> = Vec::new();

    // 1. Global agents
    let agents_dir = global_claude.join("agents");
    if agents_dir.exists()
        && let Ok(dirs) = fs::read_dir(&agents_dir)
    {
        for entry in dirs.flatten() {
            let path = entry.path();
            if path.is_file() && path.extension().is_some_and(|e| e == "md") {
                let file_name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string();
                let name = if let Ok(content) = fs::read_to_string(&path) {
                    parse_frontmatter(&content).0.unwrap_or_else(|| {
                        path.file_stem()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .to_string()
                    })
                } else {
                    path.file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string()
                };
                entries.push(AgentRemoveEntry {
                    name,
                    scope: "global".to_string(),
                    installed_via: None,
                    command: format!("rm ~/.claude/agents/{}", file_name),
                });
            }
        }
    }

    // 2. Plugin agents
    let plugins = scan_plugins(&global_claude);
    for plugin in &plugins {
        for agent in &plugin.agents {
            entries.push(AgentRemoveEntry {
                name: agent.name.clone(),
                scope: format!("plugin:{}", plugin.name),
                installed_via: Some(format!("claude plugin install {}", plugin.name)),
                command: format!("claude plugin uninstall {}", plugin.name),
            });
        }
    }

    // 3. Project agents
    if let Ok(config) = load_claude_config()
        && let Some(projects) = config.projects
    {
        for project_path in projects.keys() {
            let claude_dir = Path::new(project_path).join(".claude");
            let agents_dir = claude_dir.join("agents");
            if !agents_dir.exists() {
                continue;
            }
            if let Ok(dirs) = fs::read_dir(&agents_dir) {
                for entry in dirs.flatten() {
                    let path = entry.path();
                    if path.is_file() && path.extension().is_some_and(|e| e == "md") {
                        let file_name = path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .to_string();
                        let name = if let Ok(content) = fs::read_to_string(&path) {
                            parse_frontmatter(&content).0.unwrap_or_else(|| {
                                path.file_stem()
                                    .unwrap_or_default()
                                    .to_string_lossy()
                                    .to_string()
                            })
                        } else {
                            path.file_stem()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .to_string()
                        };
                        let short = shorten_path(project_path);
                        entries.push(AgentRemoveEntry {
                            name,
                            scope: format!("project:{}", short),
                            installed_via: None,
                            command: format!("rm {}/.claude/agents/{}", project_path, file_name),
                        });
                    }
                }
            }
        }
    }

    // Apply filter
    if let Some(ref f) = filter {
        let f_lower = f.to_lowercase();
        entries.retain(|e| e.name.to_lowercase().contains(&f_lower));
    }

    if entries.is_empty() {
        println!("{}", "No agents found.".dimmed());
        return;
    }

    println!("{} agents found\n", entries.len().to_string().cyan());

    let max_name = entries
        .iter()
        .map(|e| e.name.len())
        .max()
        .unwrap_or(10)
        .min(30);

    for entry in &entries {
        println!(
            "  {:<width$} {}",
            entry.name.bright_cyan(),
            format!("[{}]", entry.scope).dimmed(),
            width = max_name,
        );
        if let Some(ref via) = entry.installed_via {
            println!("    {} {}", "installed via:".dimmed(), via);
        }
        println!("    {} {}", "remove:".dimmed(), entry.command.bold());
        println!();
    }
}

fn mcp_ls_command(filter: Option<String>, scope: Option<String>, dupes: bool) {
    let home = dirs::home_dir().expect("Could not find home directory");
    let global_claude = home.join(".claude");

    struct McpEntry {
        name: String,
        server_type: String,
        command: Option<String>,
        scope: String,
    }

    let mut global_entries: Vec<McpEntry> = Vec::new();
    let mut user_entries: Vec<McpEntry> = Vec::new();
    let mut plugin_entries: Vec<McpEntry> = Vec::new();
    let mut project_entries: Vec<McpEntry> = Vec::new();

    // 1. Global MCP servers (~/.claude/.mcp.json)
    let global_mcp = global_claude.join(".mcp.json");
    if global_mcp.exists() {
        for server in parse_mcp_json(&global_mcp) {
            global_entries.push(McpEntry {
                name: server.name,
                server_type: server.server_type,
                command: server.command,
                scope: "global".to_string(),
            });
        }
    }

    // 2. User MCP servers (~/.claude.json top-level mcpServers)
    let user_config = home.join(".claude.json");
    if user_config.exists() {
        for server in parse_user_mcp_servers(&user_config) {
            user_entries.push(McpEntry {
                name: server.name,
                server_type: server.server_type,
                command: server.command,
                scope: "user".to_string(),
            });
        }
    }

    // 3. Plugin MCP servers (installed only)
    let plugin_mcps = load_plugin_mcp_definitions();
    for (name, server) in &plugin_mcps {
        let plugin_name = Path::new(&server.source)
            .parent()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "unknown".to_string());
        plugin_entries.push(McpEntry {
            name: name.clone(),
            server_type: server.server_type.clone(),
            command: server.command.clone(),
            scope: format!("plugin:{}", plugin_name),
        });
    }

    // 4. Project MCP servers
    let cckit_config = load_cckit_config();
    if let Ok(config) = load_claude_config()
        && let Some(projects) = config.projects
    {
        for project_path in projects.keys() {
            let project_dir = Path::new(project_path);
            if !project_dir.exists() {
                continue;
            }
            if is_path_disabled(project_path, &cckit_config.disable_paths) {
                continue;
            }
            for server in scan_mcp_servers(project_dir) {
                project_entries.push(McpEntry {
                    name: server.name,
                    server_type: server.server_type,
                    command: server.command,
                    scope: format!("project:{}", shorten_path(project_path)),
                });
            }
        }
    }

    // Combine all entries for filtering and counting
    let mut all_entries: Vec<McpEntry> = Vec::new();
    all_entries.extend(global_entries);
    all_entries.extend(user_entries);
    all_entries.extend(plugin_entries);
    all_entries.extend(project_entries);

    // Apply filters
    if let Some(ref f) = filter {
        let f_lower = f.to_lowercase();
        all_entries.retain(|e| e.name.to_lowercase().contains(&f_lower));
    }
    if let Some(ref s) = scope {
        all_entries.retain(|e| e.scope.starts_with(s.as_str()));
    }

    if all_entries.is_empty() {
        println!("{}", "No MCP servers found.".dimmed());
        return;
    }

    // --dupes mode: flat list of duplicates only
    if dupes {
        let mut by_name: std::collections::BTreeMap<String, Vec<&McpEntry>> =
            std::collections::BTreeMap::new();
        for entry in &all_entries {
            by_name.entry(entry.name.clone()).or_default().push(entry);
        }
        by_name.retain(|name, locs| {
            locs.len() > 1 && !is_mcp_dupe_excluded(name, &cckit_config.mcp_dupes_exclude)
        });
        if by_name.is_empty() {
            println!("{}", "No duplicate MCP servers found.".dimmed());
            return;
        }
        println!(
            "{} MCP servers in multiple locations\n",
            by_name.len().to_string().cyan()
        );
        let max_name = by_name.keys().map(|n| n.len()).max().unwrap_or(10).min(30);
        for (name, locations) in &by_name {
            let first = locations[0];
            let type_colored = match first.server_type.as_str() {
                "stdio" => format!("({})", first.server_type).green(),
                "http" | "sse" => format!("({})", first.server_type).cyan(),
                _ => format!("({})", first.server_type).dimmed(),
            };
            let cmd_display = first
                .command
                .as_deref()
                .map(|c| truncate_str(c, 50))
                .unwrap_or_default();
            println!(
                "  {:<width$} {} {}",
                name.bright_cyan(),
                type_colored,
                cmd_display.dimmed(),
                width = max_name,
            );
            for loc in locations {
                println!("    {} {}", "↳".dimmed(), loc.scope.dimmed());
            }
        }
        return;
    }

    // Group entries by scope category
    let section_defs: &[(&str, &str)] = &[
        ("Global", "global"),
        ("User", "user"),
        ("Plugin", "plugin:"),
        ("Project", "project:"),
    ];

    let unique_names: std::collections::BTreeSet<String> =
        all_entries.iter().map(|e| e.name.clone()).collect();
    println!(
        "{} unique MCP servers ({} total across scopes)\n",
        unique_names.len().to_string().cyan(),
        all_entries.len().to_string().dimmed()
    );

    let max_name = all_entries
        .iter()
        .map(|e| e.name.len())
        .max()
        .unwrap_or(10)
        .min(30);

    for &(section_label, scope_prefix) in section_defs {
        let section_entries: Vec<&McpEntry> = all_entries
            .iter()
            .filter(|e| {
                if scope_prefix.ends_with(':') {
                    e.scope.starts_with(scope_prefix)
                } else {
                    e.scope == scope_prefix
                }
            })
            .collect();
        if section_entries.is_empty() {
            continue;
        }

        let header = format!("── {} ({}) ", section_label, section_entries.len());
        let pad_len = 50usize.saturating_sub(header.len());
        println!("{}{}", header.bold(), "─".repeat(pad_len));

        // For project scope, group by name to show multiple project locations
        if section_label == "Project" {
            let mut by_name: std::collections::BTreeMap<String, Vec<&McpEntry>> =
                std::collections::BTreeMap::new();
            for entry in &section_entries {
                by_name.entry(entry.name.clone()).or_default().push(entry);
            }
            for (name, locations) in &by_name {
                let first = locations[0];
                let type_colored = match first.server_type.as_str() {
                    "stdio" => format!("({})", first.server_type).green(),
                    "http" | "sse" => format!("({})", first.server_type).cyan(),
                    _ => format!("({})", first.server_type).dimmed(),
                };
                let cmd_display = first
                    .command
                    .as_deref()
                    .map(|c| truncate_str(c, 50))
                    .unwrap_or_default();
                println!(
                    "  {:<width$} {} {}",
                    name.bright_cyan(),
                    type_colored,
                    cmd_display.dimmed(),
                    width = max_name,
                );
                for loc in locations {
                    let project_short = loc.scope.strip_prefix("project:").unwrap_or(&loc.scope);
                    println!("    {} {}", "↳".dimmed(), project_short.dimmed());
                }
            }
        } else {
            for entry in &section_entries {
                let type_colored = match entry.server_type.as_str() {
                    "stdio" => format!("({})", entry.server_type).green(),
                    "http" | "sse" => format!("({})", entry.server_type).cyan(),
                    _ => format!("({})", entry.server_type).dimmed(),
                };
                let cmd_display = entry
                    .command
                    .as_deref()
                    .map(|c| truncate_str(c, 50))
                    .unwrap_or_default();
                let scope_suffix = if entry.scope.starts_with("plugin:") {
                    format!(" [{}]", entry.scope).dimmed().to_string()
                } else {
                    String::new()
                };
                println!(
                    "  {:<width$} {} {}{}",
                    entry.name.bright_cyan(),
                    type_colored,
                    cmd_display.dimmed(),
                    scope_suffix,
                    width = max_name,
                );
            }
        }
        println!();
    }

    // Duplicate warnings
    let mut by_name: std::collections::BTreeMap<String, Vec<&McpEntry>> =
        std::collections::BTreeMap::new();
    for entry in &all_entries {
        by_name.entry(entry.name.clone()).or_default().push(entry);
    }
    let (duplicates, excluded): (Vec<_>, Vec<_>) = by_name
        .iter()
        .filter(|(_, locs)| {
            let scopes: std::collections::HashSet<&str> =
                locs.iter().map(|e| e.scope.as_str()).collect();
            scopes.len() > 1
        })
        .partition(|(name, _)| !is_mcp_dupe_excluded(name, &cckit_config.mcp_dupes_exclude));
    if !duplicates.is_empty() {
        let header = format!("⚠ Duplicates ({}) ", duplicates.len());
        let pad_len = 50usize.saturating_sub(header.len());
        println!("{}{}", header.yellow().bold(), "─".repeat(pad_len));
        for (name, locations) in &duplicates {
            let scopes: Vec<&str> = locations.iter().map(|e| e.scope.as_str()).collect();
            println!(
                "  {:<width$} {}",
                name.bright_cyan(),
                scopes.join(", ").yellow(),
                width = max_name,
            );
        }
        println!();
    }
    if !excluded.is_empty() {
        println!(
            "{}",
            format!(
                "{} duplicate(s) excluded by mcp_dupes_exclude config.",
                excluded.len()
            )
            .dimmed()
        );
    }
}

fn skill_copy_command(
    filter: Option<String>,
    from: Option<String>,
    name: Option<String>,
    force: bool,
) {
    let mut skills = collect_all_skills(from.as_deref());

    // Apply filter when using --name (fzf handles its own filtering via --query)
    if name.is_some()
        && let Some(ref pattern) = filter
    {
        skills.retain(|s| {
            s.info.name.contains(pattern.as_str()) || s.dir_name.contains(pattern.as_str())
        });
    }

    if skills.is_empty() {
        println!("{}", "No skills found.".yellow());
        return;
    }

    let selected = if let Some(ref skill_name) = name {
        match skills
            .iter()
            .position(|s| s.info.name == *skill_name || s.dir_name == *skill_name)
        {
            Some(idx) => idx,
            None => {
                eprintln!("{}: skill '{}' not found", "Error".red(), skill_name);
                std::process::exit(1);
            }
        }
    } else {
        match select_skill(&skills, filter.as_deref()) {
            Some(idx) => idx,
            None => {
                println!("Cancelled.");
                return;
            }
        }
    };

    let skill = &skills[selected];

    // Determine destination
    let cwd = std::env::current_dir().expect("Could not determine current directory");
    let dest_base = cwd.join(".claude").join("skills");
    let dest_dir = dest_base.join(&skill.dir_name);

    // Check for conflicts
    if dest_dir.exists() && !force {
        use std::io::{self, BufRead, Write};
        eprintln!(
            "{}: skill '{}' already exists at {}",
            "Warning".yellow(),
            skill.info.name,
            shorten_path(&dest_dir.to_string_lossy())
        );
        print!("{}", "Overwrite? (y/N): ".bold());
        io::stdout().flush().ok();

        let stdin = io::stdin();
        let line = stdin
            .lock()
            .lines()
            .next()
            .and_then(|r| r.ok())
            .unwrap_or_default();
        if line.trim().to_lowercase() != "y" {
            println!("Cancelled.");
            return;
        }
    }

    // Copy
    println!(
        "Copying skill '{}' from {} ...",
        skill.info.name.green(),
        skill.project_display.dimmed()
    );

    match copy_dir_recursive(&skill.skill_dir, &dest_dir) {
        Ok(count) => {
            println!(
                "{} Copied {} files to {}",
                "Done!".green().bold(),
                count,
                shorten_path(&dest_dir.to_string_lossy())
            );
        }
        Err(e) => {
            eprintln!("{}: {}", "Error copying skill".red(), e);
            std::process::exit(1);
        }
    }
}

/// Collect project-only skills (excluding global ~/.claude/skills/).
/// Groups by skill name and returns (unique_name, Vec<SkillSource>).
fn collect_project_skills_grouped() -> Vec<(String, Vec<SkillSource>)> {
    use std::collections::BTreeMap;

    let home = dirs::home_dir().expect("Could not find home directory");
    let mut all_skills = Vec::new();

    if let Ok(config) = load_claude_config()
        && let Some(projects) = config.projects
    {
        for project_path in projects.keys() {
            let claude_dir = Path::new(project_path).join(".claude");
            let display = shorten_path(project_path);
            for mut skill in scan_skills_with_paths(&claude_dir) {
                skill.project_display = display.clone();
                all_skills.push(skill);
            }
        }
    }

    // Also include global skills for diff comparison (marked specially)
    let global_claude = home.join(".claude");
    for mut skill in scan_skills_with_paths(&global_claude) {
        skill.project_display = "~/.claude (global)".to_string();
        all_skills.push(skill);
    }

    // Group by dir_name (canonical skill identifier)
    let mut groups: BTreeMap<String, Vec<SkillSource>> = BTreeMap::new();
    for skill in all_skills {
        groups
            .entry(skill.dir_name.clone())
            .or_default()
            .push(skill);
    }

    // Sort: skills in multiple projects first, then alphabetical
    let mut sorted: Vec<_> = groups.into_iter().collect();
    sorted.sort_by(|a, b| {
        let a_project_count =
            a.1.iter()
                .filter(|s| s.project_display != "~/.claude (global)")
                .count();
        let b_project_count =
            b.1.iter()
                .filter(|s| s.project_display != "~/.claude (global)")
                .count();
        b_project_count.cmp(&a_project_count).then(a.0.cmp(&b.0))
    });
    sorted
}

/// Check if a skill directory is an npx-installed skill (symlink to ~/.agents/ or in .skill-lock.json).
fn check_npx_installed(skill_dir: &Path, dir_name: &str) -> Option<String> {
    // Check if it's a symlink pointing to ~/.agents/
    if let Ok(target) = fs::read_link(skill_dir) {
        let target_str = target.to_string_lossy();
        if target_str.contains(".agents/") || target_str.contains("/.agents/") {
            return Some(format!("claude /uninstall-skill {}", dir_name));
        }
    }

    // Check ~/.agents/.skill-lock.json
    if let Some(home) = dirs::home_dir() {
        let lock_file = home.join(".agents").join(".skill-lock.json");
        if let Ok(content) = fs::read_to_string(&lock_file)
            && let Ok(json) = serde_json::from_str::<serde_json::Value>(&content)
            && let Some(skills) = json.get("skills").and_then(|s| s.as_object())
            && skills.contains_key(dir_name)
        {
            return Some(format!("claude /uninstall-skill {}", dir_name));
        }
    }
    None
}

/// Compare skill directories and return diff summary. Returns None if identical.
fn diff_skill_dirs(dirs: &[&Path]) -> Option<String> {
    if dirs.len() < 2 {
        return None;
    }

    let base = dirs[0];
    let mut diffs = Vec::new();

    for other in &dirs[1..] {
        let output = Command::new("diff")
            .args(["-rq"])
            .arg(base)
            .arg(other)
            .output();

        if let Ok(output) = output
            && !output.status.success()
        {
            let diff_text = String::from_utf8_lossy(&output.stdout);
            for line in diff_text.lines() {
                if !diffs.contains(&line.to_string()) {
                    diffs.push(line.to_string());
                }
            }
        }
    }

    if diffs.is_empty() {
        None
    } else {
        Some(diffs.join("\n"))
    }
}

/// Create a slug from a project display path (e.g., "~/proj-a" -> "proj-a")
fn project_slug(display: &str) -> String {
    display
        .trim_start_matches("~/")
        .trim_start_matches("~/.claude (global)")
        .replace('/', "--")
        .replace(' ', "-")
}

fn skill_promote_command(filter: Option<String>, name: Option<String>, force: bool, dry_run: bool) {
    use std::io::{self, BufRead, Write};

    let home = dirs::home_dir().expect("Could not find home directory");
    let global_skills_dir = home.join(".claude").join("skills");

    let mut groups = collect_project_skills_grouped();

    // Apply filter
    if let Some(ref pattern) = filter {
        groups.retain(|(name, _)| name.contains(pattern.as_str()));
    }

    // For selection, only show skills that have at least one project-level copy
    groups.retain(|(_, sources)| {
        sources
            .iter()
            .any(|s| s.project_display != "~/.claude (global)")
    });

    if groups.is_empty() {
        println!("{}", "No project-level skills found to promote.".yellow());
        return;
    }

    // Select skill
    let selected_name = if let Some(ref skill_name) = name {
        match groups.iter().position(|(n, _)| n == skill_name) {
            Some(_) => skill_name.clone(),
            None => {
                eprintln!(
                    "{}: skill '{}' not found in any project",
                    "Error".red(),
                    skill_name
                );
                std::process::exit(1);
            }
        }
    } else {
        // Build a flat list for selection
        let flat: Vec<SkillSource> = groups
            .iter()
            .map(|(_, sources)| {
                let project_count = sources
                    .iter()
                    .filter(|s| s.project_display != "~/.claude (global)")
                    .count();
                let has_global = sources
                    .iter()
                    .any(|s| s.project_display == "~/.claude (global)");
                let mut representative = sources
                    .iter()
                    .find(|s| s.project_display != "~/.claude (global)")
                    .unwrap()
                    .clone();
                // Annotate display with count info
                let suffix = if project_count > 1 {
                    format!("{} projects", project_count)
                } else {
                    sources
                        .iter()
                        .find(|s| s.project_display != "~/.claude (global)")
                        .map(|s| s.project_display.clone())
                        .unwrap_or_default()
                };
                let global_marker = if has_global { " +global" } else { "" };
                representative.project_display = format!("{}{}", suffix, global_marker);
                representative
            })
            .collect();

        match select_skill(&flat, filter.as_deref()) {
            Some(idx) => flat[idx].dir_name.clone(),
            None => {
                println!("Cancelled.");
                return;
            }
        }
    };

    let (_, sources) = groups.iter().find(|(n, _)| *n == selected_name).unwrap();

    // Separate project sources and global
    let project_sources: Vec<&SkillSource> = sources
        .iter()
        .filter(|s| s.project_display != "~/.claude (global)")
        .collect();
    let global_source: Option<&SkillSource> = sources
        .iter()
        .find(|s| s.project_display == "~/.claude (global)");

    let skill_display_name = &sources[0].info.name;

    println!(
        "\n{} '{}'",
        "Promoting skill:".bold(),
        skill_display_name.green()
    );
    println!(
        "  Found in {} project(s){}",
        project_sources.len(),
        if global_source.is_some() {
            " + global"
        } else {
            ""
        }
    );

    // --- Step 1: Diff check ---
    let all_dirs: Vec<&Path> = sources.iter().map(|s| s.skill_dir.as_path()).collect();
    let has_diff = diff_skill_dirs(&all_dirs);

    let chosen_source = if let Some(ref diff_summary) = has_diff {
        println!("\n{}", "Differences detected:".yellow().bold());
        for (i, src) in sources.iter().enumerate() {
            // Get last modified time of SKILL.md
            let modified = fs::metadata(src.skill_dir.join("SKILL.md"))
                .and_then(|m| m.modified())
                .ok()
                .map(|t| {
                    let dt: chrono::DateTime<chrono::Local> = t.into();
                    dt.format("%Y-%m-%d %H:%M").to_string()
                })
                .unwrap_or_else(|| "unknown".to_string());
            println!(
                "  [{}] {}  (modified: {})",
                i + 1,
                shorten_path(&src.skill_dir.to_string_lossy()),
                modified
            );
        }
        println!("\n{}", "File differences:".dimmed());
        for line in diff_summary.lines().take(20) {
            println!("  {}", line.dimmed());
        }
        if diff_summary.lines().count() > 20 {
            println!("  {} ...", "(truncated)".dimmed());
        }

        if dry_run {
            // In dry-run, just show the diff info and exit
            println!(
                "\n{}",
                "[dry-run] Run without --dry-run to select a version and promote."
                    .cyan()
                    .bold()
            );
            return;
        } else if force {
            // With --force, pick the most recently modified
            sources
                .iter()
                .max_by_key(|s| {
                    fs::metadata(s.skill_dir.join("SKILL.md"))
                        .and_then(|m| m.modified())
                        .ok()
                })
                .unwrap()
        } else {
            println!();
            print!(
                "{}",
                format!("Which version to promote? [1-{}]: ", sources.len()).bold()
            );
            io::stdout().flush().ok();

            let stdin = io::stdin();
            let line = stdin
                .lock()
                .lines()
                .next()
                .and_then(|r| r.ok())
                .unwrap_or_default();
            let num: usize = match line.trim().parse() {
                Ok(n) if n >= 1 && n <= sources.len() => n,
                _ => {
                    println!("Cancelled.");
                    return;
                }
            };
            &sources[num - 1]
        }
    } else {
        println!("  {}", "All copies are identical.".dimmed());
        project_sources[0]
    };

    // --- Step 2: npx detection ---
    let mut npx_warnings = Vec::new();
    for src in sources.iter() {
        if let Some(uninstall_cmd) = check_npx_installed(&src.skill_dir, &selected_name) {
            npx_warnings.push((src.project_display.clone(), uninstall_cmd));
        }
    }
    if !npx_warnings.is_empty() {
        println!(
            "\n{}",
            "Note: This skill was installed via npx/agents in some locations:".yellow()
        );
        for (project, cmd) in &npx_warnings {
            println!("  {} → to uninstall: {}", project, cmd.cyan());
        }
    }

    // --- Step 3: Determine destination ---
    let dest_dir = global_skills_dir.join(&selected_name);

    if dry_run {
        println!("\n{}", "[dry-run] Would perform:".cyan().bold());
        println!(
            "  Copy: {} → {}",
            shorten_path(&chosen_source.skill_dir.to_string_lossy()),
            shorten_path(&dest_dir.to_string_lossy())
        );
        for src in &project_sources {
            if src.skill_dir != chosen_source.skill_dir || global_source.is_none() {
                let action = if fs::read_link(&src.skill_dir).is_ok() {
                    "Backup & unlink"
                } else {
                    "Backup & remove"
                };
                println!(
                    "  {}: {}",
                    action,
                    shorten_path(&src.skill_dir.to_string_lossy())
                );
            }
        }
        return;
    }

    // --- Step 4: Confirm ---
    if !force {
        println!();
        println!(
            "  Source: {}",
            shorten_path(&chosen_source.skill_dir.to_string_lossy())
        );
        println!("  Dest:   {}", shorten_path(&dest_dir.to_string_lossy()));
        print!("{}", "Proceed? (y/N): ".bold());
        io::stdout().flush().ok();

        let stdin = io::stdin();
        let line = stdin
            .lock()
            .lines()
            .next()
            .and_then(|r| r.ok())
            .unwrap_or_default();
        if line.trim().to_lowercase() != "y" {
            println!("Cancelled.");
            return;
        }
    }

    // --- Step 5: Backup project copies ---
    let cwd = std::env::current_dir().expect("Could not determine current directory");
    let timestamp = chrono::Local::now().format("%Y%m%dT%H%M%S").to_string();
    let backup_base = cwd.join(".cckit").join("promote-backup").join(&timestamp);

    for src in &project_sources {
        let slug = if project_slug(&src.project_display).is_empty() {
            "unknown".to_string()
        } else {
            project_slug(&src.project_display)
        };
        let backup_dir = backup_base.join(format!("{}--{}", slug, selected_name));
        println!(
            "  Backing up {} → {}",
            shorten_path(&src.skill_dir.to_string_lossy()).dimmed(),
            shorten_path(&backup_dir.to_string_lossy()).dimmed()
        );
        if let Err(e) = copy_dir_recursive(&src.skill_dir, &backup_dir) {
            eprintln!(
                "{}: backup failed for {}: {}",
                "Error".red(),
                src.project_display,
                e
            );
            std::process::exit(1);
        }
    }

    // --- Step 6: Copy to global ---
    if dest_dir.exists() {
        // Backup existing global too
        let backup_dir = backup_base.join(format!("global--{}", selected_name));
        println!(
            "  Backing up existing global → {}",
            shorten_path(&backup_dir.to_string_lossy()).dimmed()
        );
        if let Err(e) = copy_dir_recursive(&dest_dir, &backup_dir) {
            eprintln!("{}: backup failed for global: {}", "Error".red(), e);
            std::process::exit(1);
        }
        // Remove old global
        let _ = fs::remove_dir_all(&dest_dir);
    }

    println!(
        "  Copying to {} ...",
        shorten_path(&dest_dir.to_string_lossy())
    );
    match copy_dir_recursive(&chosen_source.skill_dir, &dest_dir) {
        Ok(count) => {
            println!(
                "{} Promoted {} files to {}",
                "Done!".green().bold(),
                count,
                shorten_path(&dest_dir.to_string_lossy())
            );
        }
        Err(e) => {
            eprintln!("{}: {}", "Error copying skill".red(), e);
            std::process::exit(1);
        }
    }

    // --- Step 7: Remove project copies ---
    let removable: Vec<&&SkillSource> = project_sources
        .iter()
        .filter(|s| s.skill_dir != dest_dir)
        .collect();

    if !removable.is_empty() {
        if !force {
            println!("\n  Remove {} project-level copies?", removable.len());
            for src in &removable {
                println!("    - {}", shorten_path(&src.skill_dir.to_string_lossy()));
            }
            print!("{}", "Remove? (y/N): ".bold());
            io::stdout().flush().ok();

            let stdin = io::stdin();
            let line = stdin
                .lock()
                .lines()
                .next()
                .and_then(|r| r.ok())
                .unwrap_or_default();
            if line.trim().to_lowercase() != "y" {
                println!(
                    "Skipped removal. Backups at: {}",
                    shorten_path(&backup_base.to_string_lossy())
                );
                return;
            }
        }

        for src in &removable {
            let is_symlink = fs::read_link(&src.skill_dir).is_ok();
            let result = if is_symlink {
                // Symlink: remove the link itself (doesn't touch the target)
                fs::remove_file(&src.skill_dir)
            } else {
                fs::remove_dir_all(&src.skill_dir)
            };
            let kind = if is_symlink { "Unlinked" } else { "Removed" };
            match result {
                Ok(()) => println!(
                    "  {} {}",
                    format!("{}:", kind).red(),
                    shorten_path(&src.skill_dir.to_string_lossy())
                ),
                Err(e) => eprintln!(
                    "  {}: could not remove {}: {}",
                    "Warning".yellow(),
                    shorten_path(&src.skill_dir.to_string_lossy()),
                    e
                ),
            }
        }
    }

    println!(
        "\nBackups saved to: {}",
        shorten_path(&backup_base.to_string_lossy()).cyan()
    );
}

/// Kind of finding in skill validation
enum FindingKind {
    /// !`command` — shell command executed during skill expansion
    ShellCommand,
    /// ${VAR} — variable substitution
    Substitution,
}

/// Represents a finding from skill validation
struct SkillFinding {
    line_number: usize,
    line: String,
    command: String,
    kind: FindingKind,
}

/// A suspicious pattern found in a bundled script
struct ScriptFinding {
    file: String,
    line_number: usize,
    line: String,
    category: &'static str,
}

/// Suspicious patterns to flag in bundled scripts.
/// Not proof of malice — just "worth checking before you trust this."
const SCRIPT_SUSPICIOUS_PATTERNS: &[(&str, &[&str])] = &[
    (
        "network",
        &[
            "curl ",
            "curl\t",
            "wget ",
            "fetch(",
            "requests.",
            "requests.get",
            "requests.post",
            "http.get",
            "http.request",
            "urllib",
            "httpx",
            "aiohttp",
            "XMLHttpRequest",
            "axios",
            "got(",
            "node-fetch",
        ],
    ),
    (
        "exec/eval",
        &[
            "eval(",
            "exec(",
            "subprocess",
            "child_process",
            "os.system(",
            "os.popen(",
            "Popen(",
            "spawn(",
            "execSync(",
            "execFile(",
            "Function(",
            "vm.runIn",
        ],
    ),
    (
        "env/credentials",
        &[
            "process.env",
            "os.environ",
            "os.getenv",
            "ENV[",
            "API_KEY",
            "SECRET",
            "TOKEN",
            "PASSWORD",
            "CREDENTIAL",
            "aws_access_key",
            "aws_secret",
        ],
    ),
    (
        "encode/obfuscate",
        &[
            "base64",
            "atob(",
            "btoa(",
            "decode(",
            "\\x",
            "\\u00",
            "fromCharCode",
            "String.raw",
        ],
    ),
    (
        "destructive",
        &[
            "rm -rf",
            "rmdir",
            "shutil.rmtree",
            "os.remove",
            "fs.unlinkSync",
            "fs.rmdirSync",
            "fs.rmSync",
        ],
    ),
    (
        "exfiltration",
        &[
            "| curl",
            "| wget",
            "| nc ",
            "| ncat",
            "> /dev/tcp",
            "base64 |",
        ],
    ),
];

/// Scan script content for suspicious patterns
fn scan_script_content(filename: &str, content: &str) -> Vec<ScriptFinding> {
    let mut findings = Vec::new();
    let lower_content_lines: Vec<String> = content.lines().map(|l| l.to_lowercase()).collect();

    for (i, (line, lower)) in content.lines().zip(lower_content_lines.iter()).enumerate() {
        let trimmed = lower.trim();
        // Skip comments
        if trimmed.starts_with('#') || trimmed.starts_with("//") || trimmed.starts_with("--") {
            continue;
        }
        for &(category, patterns) in SCRIPT_SUSPICIOUS_PATTERNS {
            for &pattern in patterns {
                if lower.contains(&pattern.to_lowercase()) {
                    findings.push(ScriptFinding {
                        file: filename.to_string(),
                        line_number: i + 1,
                        line: line.to_string(),
                        category,
                    });
                    break; // one finding per category per line
                }
            }
        }
    }
    findings
}

/// Script file extensions to check
fn is_script_file(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.ends_with(".sh")
        || lower.ends_with(".bash")
        || lower.ends_with(".zsh")
        || lower.ends_with(".py")
        || lower.ends_with(".js")
        || lower.ends_with(".ts")
        || lower.ends_with(".mjs")
        || lower.ends_with(".rb")
        || lower.ends_with(".pl")
}

/// Display script findings grouped by category
fn display_script_findings(findings: &[ScriptFinding], verbose: bool) {
    if findings.is_empty() {
        return;
    }

    if verbose {
        // Group by category, show each line
        let mut by_category: std::collections::BTreeMap<&str, Vec<&ScriptFinding>> =
            std::collections::BTreeMap::new();
        for f in findings {
            by_category.entry(f.category).or_default().push(f);
        }

        println!(
            "  {} {} suspicious pattern(s) in scripts:",
            "FLAG".yellow().bold(),
            findings.len().to_string().yellow(),
        );
        for (category, items) in &by_category {
            println!("    [{}]", category.yellow().bold());
            for f in items {
                println!(
                    "      {}:{} {}",
                    f.file.dimmed(),
                    f.line_number.to_string().cyan(),
                    f.line.trim().dimmed()
                );
            }
        }
    } else {
        // Compact: one line per file with categories
        let mut by_file: std::collections::BTreeMap<&str, std::collections::BTreeSet<&str>> =
            std::collections::BTreeMap::new();
        for f in findings {
            by_file.entry(&f.file).or_default().insert(f.category);
        }
        let file_summaries: Vec<String> = by_file
            .iter()
            .map(|(file, cats)| {
                let cat_str: Vec<&&str> = cats.iter().collect();
                format!(
                    "{}({})",
                    file,
                    cat_str
                        .iter()
                        .map(|c| c.yellow().to_string())
                        .collect::<Vec<_>>()
                        .join(",")
                )
            })
            .collect();
        println!(
            "  {} scripts: {}",
            "FLAG".yellow().bold(),
            file_summaries.join("  ")
        );
    }
}

/// Parse a GitHub spec: full URL or "owner/repo[/path]" shorthand.
/// Supports:
///   https://github.com/owner/repo
///   https://github.com/owner/repo/tree/main/path/to/skill
///   owner/repo/skill-name
///   owner/repo/
/// Returns (owner, repo, optional skill path within repo)
fn parse_github_spec(spec: &str) -> Option<(String, String, Option<String>)> {
    // Full GitHub URL
    if spec.starts_with("https://github.com/") || spec.starts_with("http://github.com/") {
        let url = spec
            .trim_end_matches('/')
            .strip_prefix("https://github.com/")
            .or_else(|| {
                spec.trim_end_matches('/')
                    .strip_prefix("http://github.com/")
            })?;
        // url is now "owner/repo" or "owner/repo/tree/branch/path..."
        let parts: Vec<&str> = url.splitn(3, '/').collect();
        if parts.len() < 2 {
            return None;
        }
        let owner = parts[0].to_string();
        let repo = parts[1].to_string();
        if parts.len() == 2 {
            // https://github.com/owner/repo
            return Some((owner, repo, None));
        }
        // parts[2] might be "tree/main/path/to/skill" or "tree/branch"
        let rest = parts[2];
        if let Some(after_tree) = rest.strip_prefix("tree/") {
            // Skip "branch/" part
            if let Some((_branch, path)) = after_tree.split_once('/') {
                let path = path.trim_end_matches('/');
                if path.is_empty() {
                    return Some((owner, repo, None));
                }
                return Some((owner, repo, Some(path.to_string())));
            }
            // Just "tree/branch" with no further path
            return Some((owner, repo, None));
        }
        return Some((owner, repo, None));
    }

    // Short form: owner/repo[/skill]
    let parts: Vec<&str> = spec.splitn(3, '/').collect();
    match parts.len() {
        2 => {
            let repo = parts[1].trim_end_matches('/');
            Some((parts[0].to_string(), repo.to_string(), None))
        }
        3 => {
            let skill = parts[2].trim_end_matches('/');
            if skill.is_empty() {
                Some((parts[0].to_string(), parts[1].to_string(), None))
            } else {
                Some((
                    parts[0].to_string(),
                    parts[1].to_string(),
                    Some(skill.to_string()),
                ))
            }
        }
        _ => None,
    }
}

/// Scan SKILL.md content for !`command` patterns (shell commands executed during skill expansion).
/// These commands run automatically before Claude sees the prompt — a security concern for untrusted skills.
/// Also detects ${VARIABLE} substitutions for awareness.
fn find_shell_commands(content: &str) -> Vec<SkillFinding> {
    let mut findings = Vec::new();
    // !`command` — the dynamic context injection syntax
    let re_bang_backtick = regex_lite::Regex::new(r"!\x60([^\x60]+)\x60").unwrap();
    // ${VAR} substitutions (CLAUDE_SESSION_ID, CLAUDE_SKILL_DIR, etc.)
    let re_substitution = regex_lite::Regex::new(r"\$\{([A-Z_]+)\}").unwrap();
    let in_code_block = &mut false;

    for (i, line) in content.lines().enumerate() {
        if line.trim_start().starts_with("```") {
            *in_code_block = !*in_code_block;
            continue;
        }
        // Skip content inside fenced code blocks (examples/templates, not actual directives)
        if *in_code_block {
            continue;
        }

        for cap in re_bang_backtick.captures_iter(line) {
            findings.push(SkillFinding {
                line_number: i + 1,
                line: line.to_string(),
                command: format!("!`{}`", &cap[1]),
                kind: FindingKind::ShellCommand,
            });
        }
        for cap in re_substitution.captures_iter(line) {
            findings.push(SkillFinding {
                line_number: i + 1,
                line: line.to_string(),
                command: format!("${{{}}}", &cap[1]),
                kind: FindingKind::Substitution,
            });
        }
    }
    findings
}

/// Display validation results
fn display_findings(skill_name: &str, content: &str, findings: &[SkillFinding], verbose: bool) {
    let shell_cmds: Vec<&SkillFinding> = findings
        .iter()
        .filter(|f| matches!(f.kind, FindingKind::ShellCommand))
        .collect();
    let substitutions: Vec<&SkillFinding> = findings
        .iter()
        .filter(|f| matches!(f.kind, FindingKind::Substitution))
        .collect();

    let line_count = content.lines().count();
    let allowed_tools = extract_frontmatter_field(content, "allowed-tools");
    let has_bash = allowed_tools
        .as_ref()
        .is_some_and(|a| a.to_lowercase().contains("bash"));

    if shell_cmds.is_empty() && substitutions.is_empty() {
        // Compact OK line
        println!(
            "{} {} {}",
            "OK".green().bold(),
            skill_name.green(),
            format!("({} lines)", line_count).dimmed()
        );
        if verbose {
            print_frontmatter_details(content, &shell_cmds, &allowed_tools, has_bash);
        }
        return;
    }

    // Summary line
    let mut parts = Vec::new();
    if !shell_cmds.is_empty() {
        parts.push(
            format!("{} shell cmd", shell_cmds.len())
                .yellow()
                .to_string(),
        );
    }
    if !substitutions.is_empty() {
        parts.push(
            format!("{} substitution", substitutions.len())
                .cyan()
                .to_string(),
        );
    }
    println!(
        "{} {} — {}  {}",
        "WARN".yellow().bold(),
        skill_name.green(),
        parts.join(", "),
        format!("({} lines)", line_count).dimmed()
    );

    // Shell commands: always show (these are the main concern)
    for f in &shell_cmds {
        if verbose {
            println!(
                "  {}:{} {}",
                "line".dimmed(),
                f.line_number.to_string().cyan(),
                f.command.red().bold()
            );
            println!("    {}", f.line.trim().dimmed());
        } else {
            println!(
                "  {} {}",
                format!("L{}", f.line_number).dimmed(),
                f.command.red()
            );
        }
    }

    // Substitutions: compact
    if !substitutions.is_empty() {
        let vars: Vec<&str> = substitutions.iter().map(|f| f.command.as_str()).collect();
        println!("  {} {}", "vars:".dimmed(), vars.join(", ").cyan());
    }

    // allowed-tools warning (always show if relevant)
    if has_bash {
        println!(
            "  {} allowed-tools includes Bash — shell commands will execute",
            "!".red().bold()
        );
    } else if !shell_cmds.is_empty() && allowed_tools.is_none() {
        println!(
            "  {} no allowed-tools — shell commands may be blocked",
            "?".yellow()
        );
    }

    if verbose {
        print_frontmatter_details(content, &shell_cmds, &allowed_tools, has_bash);
    }
}

fn print_frontmatter_details(
    content: &str,
    _shell_cmds: &[&SkillFinding],
    allowed_tools: &Option<String>,
    _has_bash: bool,
) {
    println!("{}", "--- frontmatter ---".dimmed());
    if let Some(name) = extract_frontmatter_field(content, "name") {
        println!("  {}: {}", "name".dimmed(), name);
    }
    if let Some(desc) = extract_frontmatter_field(content, "description") {
        println!("  {}: {}", "desc".dimmed(), desc);
    }
    if let Some(allowed) = allowed_tools {
        println!("  {}: {}", "allowed-tools".dimmed(), allowed);
    }
    if let Some(context) = extract_frontmatter_field(content, "context") {
        println!("  {}: {}", "context".dimmed(), context);
    }
}

/// Scan all scripts in a local skill directory and display findings
fn scan_local_scripts(skill_dir: &std::path::Path, verbose: bool) {
    let mut all_findings = Vec::new();
    scan_local_scripts_recursive(skill_dir, skill_dir, &mut all_findings);
    display_script_findings(&all_findings, verbose);
}

fn scan_local_scripts_recursive(
    base: &std::path::Path,
    dir: &std::path::Path,
    findings: &mut Vec<ScriptFinding>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            scan_local_scripts_recursive(base, &p, findings);
        } else if let Some(name) = p.file_name().and_then(|n| n.to_str())
            && is_script_file(name)
            && let Ok(content) = fs::read_to_string(&p)
        {
            let rel = p.strip_prefix(base).unwrap_or(&p);
            let display = rel.to_string_lossy().to_string();
            let mut file_findings = scan_script_content(&display, &content);
            findings.append(&mut file_findings);
        }
    }
}

/// Scan scripts in a remote GitHub skill directory and display findings.
/// `skill_md_path` is like "plugins/nano-banana/skills/nano-banana/SKILL.md"
fn scan_remote_scripts(owner: &str, repo: &str, skill_md_path: &str, verbose: bool) {
    // Derive skill directory prefix from SKILL.md path
    let skill_dir = skill_md_path
        .strip_suffix("/SKILL.md")
        .or_else(|| skill_md_path.strip_suffix("SKILL.md"))
        .unwrap_or("");

    // Use the tree API to find script files under this directory
    let url = format!(
        "https://api.github.com/repos/{}/{}/git/trees/main?recursive=1",
        owner, repo
    );
    let Ok(mut response) = ureq::get(&url)
        .header("Accept", "application/vnd.github.v3+json")
        .header("User-Agent", "cckit")
        .call()
    else {
        return;
    };

    let Ok(body) = response.body_mut().read_json::<serde_json::Value>() else {
        return;
    };
    let Some(tree) = body.get("tree").and_then(|t| t.as_array()) else {
        return;
    };

    let script_paths: Vec<String> = tree
        .iter()
        .filter_map(|e| {
            let path = e.get("path")?.as_str()?;
            let etype = e.get("type")?.as_str()?;
            if etype != "blob" {
                return None;
            }
            // Must be under the skill directory
            if !skill_dir.is_empty() && !path.starts_with(skill_dir) {
                return None;
            }
            let filename = path.rsplit('/').next().unwrap_or(path);
            if is_script_file(filename) {
                Some(path.to_string())
            } else {
                None
            }
        })
        .collect();

    if script_paths.is_empty() {
        return;
    }

    let mut all_findings = Vec::new();
    for script_path in &script_paths {
        if let Ok(content) = github_fetch_raw(owner, repo, script_path) {
            let display = if !skill_dir.is_empty() {
                script_path
                    .strip_prefix(skill_dir)
                    .unwrap_or(script_path)
                    .trim_start_matches('/')
            } else {
                script_path
            };
            let mut file_findings = scan_script_content(display, &content);
            all_findings.append(&mut file_findings);
        }
    }
    display_script_findings(&all_findings, verbose);
}

fn extract_frontmatter_field(content: &str, field: &str) -> Option<String> {
    let lines: Vec<&str> = content.lines().collect();
    if lines.first().is_none_or(|l| l.trim() != "---") {
        return None;
    }
    for line in lines.iter().skip(1) {
        if line.trim() == "---" {
            break;
        }
        if let Some(rest) = line.strip_prefix(&format!("{}:", field)) {
            return Some(rest.trim().to_string());
        }
    }
    None
}

/// Interactive checkbox multi-select using crossterm raw mode.
/// Returns indices of selected items.
/// Controls: Up/Down to move, Space to toggle, 'a' to toggle all, Enter to confirm, q/Esc to cancel.
fn checkbox_select(items: &[&str]) -> Vec<usize> {
    use crossterm::{
        cursor,
        event::{self, Event, KeyCode, KeyEvent, KeyModifiers},
        execute,
        terminal::{self, ClearType},
    };
    use std::io::Write;

    let mut stdout = std::io::stdout();
    let mut checked = vec![false; items.len()];
    let mut cursor_pos: usize = 0;

    // Enter raw mode
    if terminal::enable_raw_mode().is_err() {
        // Fallback to simple input if raw mode fails
        return checkbox_select_fallback(items);
    }

    let header = format!(
        "{} skill(s) found. Space=toggle  a=all  Enter=confirm  q=quit",
        items.len().to_string().cyan()
    );

    let render = |stdout: &mut std::io::Stdout, checked: &[bool], cursor_pos: usize| {
        // Move up to redraw (header + items)
        for _ in 0..items.len() + 1 {
            execute!(
                stdout,
                cursor::MoveUp(1),
                terminal::Clear(ClearType::CurrentLine)
            )
            .ok();
        }
        execute!(stdout, cursor::MoveToColumn(0)).ok();
        write!(stdout, "{}\r\n", header).ok();
        for (i, item) in items.iter().enumerate() {
            let marker = if cursor_pos == i { ">" } else { " " };
            let check = if checked[i] { "[x]" } else { "[ ]" };
            let line = if cursor_pos == i {
                format!(" {} {} {}", marker, check, item.to_string().green().bold())
            } else {
                format!(" {} {} {}", marker, check, item)
            };
            write!(stdout, "{}\r\n", line).ok();
        }
        stdout.flush().ok();
    };

    // Initial draw
    write!(stdout, "{}\r\n", header).ok();
    for (i, item) in items.iter().enumerate() {
        let marker = if cursor_pos == i { ">" } else { " " };
        let check = "[ ]";
        let line = if cursor_pos == i {
            format!(" {} {} {}", marker, check, item.to_string().green().bold())
        } else {
            format!(" {} {} {}", marker, check, item)
        };
        write!(stdout, "{}\r\n", line).ok();
    }
    stdout.flush().ok();

    loop {
        if let Ok(Event::Key(KeyEvent {
            code, modifiers, ..
        })) = event::read()
        {
            match code {
                KeyCode::Up | KeyCode::Char('k') => {
                    cursor_pos = cursor_pos.saturating_sub(1);
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if cursor_pos < items.len() - 1 {
                        cursor_pos += 1;
                    }
                }
                KeyCode::Char(' ') => {
                    checked[cursor_pos] = !checked[cursor_pos];
                }
                KeyCode::Char('a') => {
                    let all_checked = checked.iter().all(|&c| c);
                    checked.fill(!all_checked);
                }
                KeyCode::Enter => {
                    terminal::disable_raw_mode().ok();
                    println!();
                    return checked
                        .iter()
                        .enumerate()
                        .filter(|(_, c)| **c)
                        .map(|(i, _)| i)
                        .collect();
                }
                KeyCode::Char('q') | KeyCode::Esc => {
                    terminal::disable_raw_mode().ok();
                    println!();
                    return vec![];
                }
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    terminal::disable_raw_mode().ok();
                    println!();
                    return vec![];
                }
                _ => {}
            }
            render(&mut stdout, &checked, cursor_pos);
        }
    }
}

/// Fallback checkbox selection without raw mode (simple text input).
fn checkbox_select_fallback(items: &[&str]) -> Vec<usize> {
    use std::io::Write;

    println!("{} skill(s) found:\n", items.len().to_string().cyan());
    for (i, item) in items.iter().enumerate() {
        println!("  {} {}", format!("[{}]", i + 1).dimmed(), item.green());
    }
    print!(
        "\n{}",
        "Enter numbers to validate (e.g. 1 3 5, or 'a' for all, 'q' to quit): ".bold()
    );
    std::io::stdout().flush().ok();

    let mut input = String::new();
    if std::io::stdin().read_line(&mut input).is_err() {
        return vec![];
    }
    let input = input.trim();
    if input == "q" || input.is_empty() {
        return vec![];
    }
    if input == "a" {
        return (0..items.len()).collect();
    }
    input
        .split_whitespace()
        .filter_map(|s| s.parse::<usize>().ok())
        .filter(|&n| n >= 1 && n <= items.len())
        .map(|n| n - 1)
        .collect()
}

/// Find all SKILL.md files in a GitHub repo using the recursive tree API.
/// Returns paths like "plugins/nano-banana/skills/nano-banana/SKILL.md".
fn github_find_skill_files(owner: &str, repo: &str) -> Result<Vec<String>, String> {
    let url = format!(
        "https://api.github.com/repos/{}/{}/git/trees/main?recursive=1",
        owner, repo
    );
    let mut response = ureq::get(&url)
        .header("Accept", "application/vnd.github.v3+json")
        .header("User-Agent", "cckit")
        .call()
        .map_err(|e| format!("GitHub API error: {}", e))?;

    let body: serde_json::Value = response
        .body_mut()
        .read_json()
        .map_err(|e| format!("JSON parse error: {}", e))?;

    let tree = body
        .get("tree")
        .and_then(|t| t.as_array())
        .ok_or_else(|| "Expected tree array from GitHub API".to_string())?;

    let skill_files: Vec<String> = tree
        .iter()
        .filter_map(|e| {
            let path = e.get("path")?.as_str()?;
            if path.ends_with("/SKILL.md") || path == "SKILL.md" {
                Some(path.to_string())
            } else {
                None
            }
        })
        .collect();

    Ok(skill_files)
}

/// Fetch raw file content from GitHub
fn github_fetch_raw(owner: &str, repo: &str, path: &str) -> Result<String, String> {
    let url = format!(
        "https://raw.githubusercontent.com/{}/{}/main/{}",
        owner, repo, path
    );
    let mut response = ureq::get(&url)
        .header("User-Agent", "cckit")
        .call()
        .map_err(|e| format!("Fetch error: {}", e))?;

    response
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("Read error: {}", e))
}

/// Collect all local SKILL.md paths (global + all projects from ~/.claude.json).
/// Returns Vec<(display_name, path_to_skill_md)>.
fn collect_local_skill_paths() -> Vec<(String, std::path::PathBuf)> {
    let mut results = Vec::new();
    let mut seen = std::collections::HashSet::new();

    let home = dirs::home_dir().expect("Could not find home directory");

    // Helper to add skills from a directory
    let add_from_dir =
        |dir: &Path,
         scope: &str,
         results: &mut Vec<(String, std::path::PathBuf)>,
         seen: &mut std::collections::HashSet<std::path::PathBuf>| {
            let skills_dir = dir.join("skills");
            if !skills_dir.exists() {
                return;
            }
            let Ok(entries) = fs::read_dir(&skills_dir) else {
                return;
            };
            for entry in entries.flatten() {
                let p = entry.path();
                // Resolve symlink for is_dir check
                let is_dir = if p.is_symlink() {
                    fs::read_link(&p).is_ok_and(|t| t.is_dir())
                } else {
                    p.is_dir()
                };
                if !is_dir {
                    continue;
                }
                let skill_file = p.join("SKILL.md");
                let canonical =
                    fs::canonicalize(&skill_file).unwrap_or_else(|_| skill_file.clone());
                if skill_file.exists() && seen.insert(canonical) {
                    let name = p
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string();
                    results.push((
                        format!("{} {}", name, format!("({})", scope).dimmed()),
                        skill_file,
                    ));
                }
            }
        };

    // 1. Global skills (~/.claude/skills/)
    add_from_dir(&home.join(".claude"), "global", &mut results, &mut seen);

    // 2. All projects from ~/.claude.json
    if let Ok(config) = load_claude_config()
        && let Some(projects) = config.projects
    {
        for project_path in projects.keys() {
            let claude_dir = Path::new(project_path).join(".claude");
            let scope = shorten_path(project_path);
            add_from_dir(&claude_dir, &scope, &mut results, &mut seen);
        }
    }

    results.sort_by(|a, b| a.0.cmp(&b.0));
    results
}

fn skill_validate_command(spec: Option<&str>, verbose: bool) {
    // No spec — validate all installed local skills
    let Some(spec) = spec else {
        let skills = collect_local_skill_paths();
        if skills.is_empty() {
            println!("{}", "No installed skills found.".yellow());
            return;
        }

        let displays: Vec<&str> = skills.iter().map(|(name, _)| name.as_str()).collect();
        let selected = checkbox_select(&displays);
        if selected.is_empty() {
            return;
        }

        for (i, idx) in selected.iter().enumerate() {
            let (name, path) = &skills[*idx];
            match fs::read_to_string(path) {
                Ok(content) => {
                    let findings = find_shell_commands(&content);
                    display_findings(name, &content, &findings, verbose);
                    // Scan bundled scripts in the skill directory
                    if let Some(skill_dir) = path.parent() {
                        scan_local_scripts(skill_dir, verbose);
                    }
                }
                Err(e) => {
                    eprintln!("{}: {}: {}", "Error".red(), name, e);
                }
            }
            if selected.len() > 1 && i < selected.len() - 1 {
                println!("{}", "─".repeat(60).dimmed());
            }
        }
        return;
    };

    let path = std::path::Path::new(spec);

    // Local path?
    if path.exists() || spec.starts_with('.') || spec.starts_with('/') {
        let skill_file = if path.is_dir() {
            path.join("SKILL.md")
        } else {
            path.to_path_buf()
        };
        match fs::read_to_string(&skill_file) {
            Ok(content) => {
                let name = path
                    .file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy();
                let findings = find_shell_commands(&content);
                display_findings(&name, &content, &findings, verbose);
                // Scan bundled scripts
                let skill_dir = if path.is_dir() {
                    path
                } else {
                    skill_file.parent().unwrap_or(path)
                };
                scan_local_scripts(skill_dir, verbose);
            }
            Err(e) => {
                eprintln!("{}: {}: {}", "Error".red(), skill_file.display(), e);
                std::process::exit(1);
            }
        }
        return;
    }

    // GitHub spec
    let Some((owner, repo, skill_path)) = parse_github_spec(spec) else {
        eprintln!(
            "{}: invalid spec '{}'. Expected owner/repo/skill-name or owner/repo/",
            "Error".red(),
            spec
        );
        std::process::exit(1);
    };

    // Helper: validate and display a SKILL.md fetched from GitHub
    let validate_remote = |owner: &str, repo: &str, skill_md_path: &str, display_name: &str| {
        println!(
            "Fetching {}/{}/{}...\n",
            owner.dimmed(),
            repo.dimmed(),
            skill_md_path.green()
        );
        match github_fetch_raw(owner, repo, skill_md_path) {
            Ok(content) => {
                let findings = find_shell_commands(&content);
                display_findings(display_name, &content, &findings, verbose);
                scan_remote_scripts(owner, repo, skill_md_path, verbose);
            }
            Err(e) => {
                eprintln!("{}: {}", "Error".red(), e);
                std::process::exit(1);
            }
        }
    };

    if let Some(ref skill_name) = skill_path {
        // Try skill_name/SKILL.md first, fall back to SKILL.md at path directly
        let skill_md_path = format!("{}/SKILL.md", skill_name);
        if github_fetch_raw(&owner, &repo, &skill_md_path).is_ok() {
            validate_remote(&owner, &repo, &skill_md_path, skill_name);
        } else {
            // Maybe it's a direct path to a dir with SKILL.md, or SKILL.md itself
            let path = if skill_name.ends_with("SKILL.md") {
                skill_name.clone()
            } else {
                format!("{}/SKILL.md", skill_name.trim_end_matches('/'))
            };
            validate_remote(&owner, &repo, &path, skill_name);
        }
        return;
    }

    // No skill path specified — find all SKILL.md files in the repo
    println!(
        "Searching for skills in {}/{}...\n",
        owner.cyan(),
        repo.cyan()
    );
    let skill_files = match github_find_skill_files(&owner, &repo) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("{}: {}", "Error".red(), e);
            std::process::exit(1);
        }
    };

    if skill_files.is_empty() {
        println!("{}", "No SKILL.md files found in repository.".yellow());
        return;
    }

    if skill_files.len() == 1 {
        // Single skill — validate directly
        let path = &skill_files[0];
        let display = path.trim_end_matches("/SKILL.md");
        let display = if display == "SKILL.md" {
            &repo
        } else {
            display
        };
        validate_remote(&owner, &repo, path, display);
        return;
    }

    // Multiple skills — interactive checkbox selection
    let displays: Vec<&str> = skill_files
        .iter()
        .map(|f| f.trim_end_matches("/SKILL.md"))
        .collect();
    let selected = checkbox_select(&displays);
    if selected.is_empty() {
        return;
    }

    for idx in &selected {
        let path = &skill_files[*idx];
        let display = displays[*idx];
        validate_remote(&owner, &repo, path, display);
        if selected.len() > 1 {
            println!("{}", "─".repeat(60).dimmed());
        }
    }
}

fn scan_agents(dir: &Path) -> Vec<AgentInfo> {
    let agents_dir = dir.join("agents");
    let mut agents = Vec::new();

    if !agents_dir.exists() {
        return agents;
    }

    if let Ok(entries) = fs::read_dir(&agents_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file()
                && path.extension().is_some_and(|e| e == "md")
                && let Ok(content) = fs::read_to_string(&path)
            {
                let (name, description) = parse_frontmatter(&content);
                let name = name.unwrap_or_else(|| {
                    path.file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string()
                });
                agents.push(AgentInfo { name, description });
            }
        }
    }

    agents
}

fn scan_commands(dir: &Path) -> Vec<CommandInfo> {
    let commands_dir = dir.join("commands");
    let mut commands = Vec::new();

    if !commands_dir.exists() {
        return commands;
    }

    fn scan_dir(dir: &Path, commands: &mut Vec<CommandInfo>) {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    // Recursively scan subdirectories
                    scan_dir(&path, commands);
                } else if path.is_file()
                    && path.extension().is_some_and(|e| e == "md")
                    && let Ok(content) = fs::read_to_string(&path)
                {
                    let (name, description) = parse_frontmatter(&content);
                    let name = name.unwrap_or_else(|| {
                        path.file_stem()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .to_string()
                    });
                    commands.push(CommandInfo { name, description });
                }
            }
        }
    }

    scan_dir(&commands_dir, &mut commands);
    commands
}

/// Parse user-scope MCP servers from ~/.claude.json top-level "mcpServers" key.
/// Unlike parse_mcp_json, this does NOT fall back to treating all top-level keys as servers.
fn parse_user_mcp_servers(config_file: &Path) -> Vec<McpServerInfo> {
    let mut servers = Vec::new();
    let content = match fs::read_to_string(config_file) {
        Ok(c) => c,
        Err(_) => return servers,
    };
    let json: serde_json::Value = match serde_json::from_str(&content) {
        Ok(v) => v,
        Err(_) => return servers,
    };
    let source = config_file.to_string_lossy().to_string();
    if let Some(mcp_servers) = json.get("mcpServers").and_then(|v| v.as_object()) {
        for (name, config) in mcp_servers {
            let has_command = config.get("command").is_some();
            let server_type = config
                .get("type")
                .and_then(|v| v.as_str())
                .unwrap_or(if has_command { "stdio" } else { "http" })
                .to_string();
            let command = config.get("command").and_then(|v| v.as_str()).map(|s| {
                let args = config
                    .get("args")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str())
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .unwrap_or_default();
                if args.is_empty() {
                    s.to_string()
                } else {
                    format!("{} {}", s, args)
                }
            });
            servers.push(McpServerInfo {
                name: name.clone(),
                server_type,
                command,
                source: source.clone(),
            });
        }
    }
    servers
}

fn parse_mcp_json(mcp_file: &Path) -> Vec<McpServerInfo> {
    let mut servers = Vec::new();
    if !mcp_file.exists() {
        return servers;
    }

    let source = mcp_file.to_string_lossy().to_string();

    let content = match fs::read_to_string(mcp_file) {
        Ok(c) => c,
        Err(_) => return servers,
    };

    let json: serde_json::Value = match serde_json::from_str(&content) {
        Ok(v) => v,
        Err(_) => return servers,
    };

    // Support both {"mcpServers": {...}} and {"name": {...}} (plugin format)
    let mcp_obj = json
        .get("mcpServers")
        .and_then(|v| v.as_object())
        .or_else(|| json.as_object());

    if let Some(mcp_servers) = mcp_obj {
        for (name, config) in mcp_servers {
            let has_command = config.get("command").is_some();
            let server_type = config
                .get("type")
                .and_then(|v| v.as_str())
                .unwrap_or(if has_command { "stdio" } else { "http" })
                .to_string();
            let command = config.get("command").and_then(|v| v.as_str()).map(|s| {
                let args = config
                    .get("args")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str())
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .unwrap_or_default();
                if args.is_empty() {
                    s.to_string()
                } else {
                    format!("{} {}", s, args)
                }
            });
            servers.push(McpServerInfo {
                name: name.clone(),
                server_type,
                command,
                source: source.clone(),
            });
        }
    }

    servers
}

fn installed_plugin_names() -> std::collections::HashSet<String> {
    let mut names = std::collections::HashSet::new();
    let home = match dirs::home_dir() {
        Some(h) => h,
        None => return names,
    };

    let installed_file = home.join(".claude/plugins/installed_plugins.json");
    if let Ok(content) = fs::read_to_string(&installed_file)
        && let Ok(json) = serde_json::from_str::<serde_json::Value>(&content)
        && let Some(plugins) = json.get("plugins").and_then(|v| v.as_object())
    {
        for key in plugins.keys() {
            if let Some(name) = key.split('@').next() {
                names.insert(name.to_string());
            }
        }
    }

    names
}

fn load_plugin_mcp_definitions() -> std::collections::HashMap<String, McpServerInfo> {
    let mut map = std::collections::HashMap::new();
    let home = match dirs::home_dir() {
        Some(h) => h,
        None => return map,
    };

    let plugins_dir = home.join(".claude/plugins/marketplaces");
    if !plugins_dir.exists() {
        return map;
    }

    let installed = installed_plugin_names();

    let marketplace_entries = match fs::read_dir(&plugins_dir) {
        Ok(e) => e,
        Err(_) => return map,
    };
    for marketplace in marketplace_entries.flatten() {
        let ext_dir = marketplace.path().join("external_plugins");
        if !ext_dir.is_dir() {
            continue;
        }
        let plugin_entries = match fs::read_dir(&ext_dir) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for plugin in plugin_entries.flatten() {
            let plugin_name = plugin.file_name().to_string_lossy().to_string();
            if !installed.contains(&plugin_name) {
                continue;
            }
            let mcp_file = plugin.path().join(".mcp.json");
            if mcp_file.exists() {
                for info in parse_mcp_json(&mcp_file) {
                    map.insert(info.name.clone(), info);
                }
            }
        }
    }
    map
}

fn scan_mcp_servers(project_dir: &Path) -> Vec<McpServerInfo> {
    // enabledMcpjsonServers in settings.local.json only approves names from this
    // .mcp.json; an approval with no definition here is residue, not a server.
    let mut servers = parse_mcp_json(&project_dir.join(".mcp.json"));
    servers.sort_by(|a, b| a.name.cmp(&b.name));
    servers
}

#[derive(Debug)]
struct McpSource {
    project_display: String,
    server_name: String,
    config: serde_json::Value,
    info: McpServerInfo,
}

fn scan_mcp_sources(project_dir: &Path) -> Vec<McpSource> {
    let mcp_file = project_dir.join(".mcp.json");
    let mut sources = Vec::new();

    if !mcp_file.exists() {
        return sources;
    }

    let source_path = mcp_file.to_string_lossy().to_string();

    let content = match fs::read_to_string(&mcp_file) {
        Ok(c) => c,
        Err(_) => return sources,
    };

    let json: serde_json::Value = match serde_json::from_str(&content) {
        Ok(v) => v,
        Err(_) => return sources,
    };

    if let Some(mcp_servers) = json.get("mcpServers").and_then(|v| v.as_object()) {
        for (name, config) in mcp_servers {
            let has_command = config.get("command").is_some();
            let server_type = config
                .get("type")
                .and_then(|v| v.as_str())
                .unwrap_or(if has_command { "stdio" } else { "http" })
                .to_string();
            let command = config.get("command").and_then(|v| v.as_str()).map(|s| {
                let args = config
                    .get("args")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str())
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .unwrap_or_default();
                if args.is_empty() {
                    s.to_string()
                } else {
                    format!("{} {}", s, args)
                }
            });
            sources.push(McpSource {
                project_display: String::new(),
                server_name: name.clone(),
                config: config.clone(),
                info: McpServerInfo {
                    name: name.clone(),
                    server_type,
                    command,
                    source: source_path.clone(),
                },
            });
        }
    }

    sources.sort_by(|a, b| a.server_name.cmp(&b.server_name));
    sources
}

fn collect_all_mcp_servers(from: Option<&str>) -> Vec<McpSource> {
    let mut all = Vec::new();
    let cwd = std::env::current_dir().ok();

    if let Some(project_path) = from {
        let display = shorten_path(project_path);
        for mut src in scan_mcp_sources(Path::new(project_path)) {
            src.project_display = display.clone();
            all.push(src);
        }
    } else {
        if let Ok(config) = load_claude_config()
            && let Some(projects) = config.projects
        {
            for project_path in projects.keys() {
                let display = shorten_path(project_path);
                for mut src in scan_mcp_sources(Path::new(project_path)) {
                    src.project_display = display.clone();
                    all.push(src);
                }
            }
        }
    }

    // Exclude MCP servers from the current project
    if let Some(ref cwd_path) = cwd {
        let cwd_str = cwd_path.to_string_lossy().to_string();
        all.retain(|s| !s.info.source.starts_with(&cwd_str));
    }

    all.sort_by(|a, b| a.server_name.cmp(&b.server_name));
    all
}

/// True when a parsed `.mcp.json` carries no real server config: either an empty
/// object, or only an empty `mcpServers` map with no other top-level keys.
fn is_empty_mcp_json(json: &serde_json::Value) -> bool {
    let obj = match json.as_object() {
        Some(o) => o,
        None => return false,
    };
    if obj.keys().any(|k| k != "mcpServers") {
        return false;
    }
    match obj.get("mcpServers") {
        Some(serde_json::Value::Object(m)) => m.is_empty(),
        None => true, // `{}` with no keys at all
        _ => false,
    }
}

/// Names present in an approval array but absent from the project's live set.
fn stale_names(approvals: &[String], live: &std::collections::HashSet<String>) -> Vec<String> {
    approvals
        .iter()
        .filter(|n| !live.contains(*n))
        .cloned()
        .collect()
}

/// Project paths for which `exists` returns false. The predicate is injected so the
/// logic is testable without touching the filesystem.
fn filter_dead_paths<F: Fn(&str) -> bool>(paths: &[String], exists: F) -> Vec<String> {
    paths.iter().filter(|p| !exists(p)).cloned().collect()
}

#[derive(Debug)]
struct StaleApproval {
    /// Path to the `settings.local.json` holding the approval.
    file: std::path::PathBuf,
    /// The orphaned server name.
    name: String,
}

#[derive(Debug, Default)]
struct McpPrunePlan {
    enabled_removals: Vec<StaleApproval>,
    disabled_removals: Vec<StaleApproval>,
    empty_mcp_json: Vec<std::path::PathBuf>,
    dead_paths: Vec<String>,
}

impl McpPrunePlan {
    fn is_empty(&self) -> bool {
        self.enabled_removals.is_empty()
            && self.disabled_removals.is_empty()
            && self.empty_mcp_json.is_empty()
            && self.dead_paths.is_empty()
    }
}

/// Scan all projects in `~/.claude.json` and collect stale MCP residue.
fn compute_mcp_prune_plan() -> McpPrunePlan {
    let mut plan = McpPrunePlan::default();

    let config = match load_claude_config() {
        Ok(c) => c,
        Err(_) => return plan,
    };
    let projects = match config.projects {
        Some(p) => p,
        None => return plan,
    };

    let cckit_config = load_cckit_config();

    // D: dead project paths (report-only), excluding ignored paths
    let paths: Vec<String> = projects
        .keys()
        .filter(|p| !is_path_disabled(p, &cckit_config.disable_paths))
        .cloned()
        .collect();
    plan.dead_paths = filter_dead_paths(&paths, |p| Path::new(p).exists());

    for path in projects.keys() {
        let project_dir = Path::new(path);
        if !project_dir.exists() {
            continue;
        }
        if is_path_disabled(path, &cckit_config.disable_paths) {
            continue;
        }

        // Live set = project .mcp.json only. Approvals apply to .mcp.json servers, so
        // a same-named server in user/global/local scope or a plugin does not keep an
        // approval alive.
        let live: std::collections::HashSet<String> =
            parse_mcp_json(&project_dir.join(".mcp.json"))
                .into_iter()
                .map(|s| s.name)
                .collect();

        // C: empty .mcp.json
        let mcp_file = project_dir.join(".mcp.json");
        if let Ok(content) = fs::read_to_string(&mcp_file)
            && let Ok(json) = serde_json::from_str::<serde_json::Value>(&content)
            && is_empty_mcp_json(&json)
        {
            plan.empty_mcp_json.push(mcp_file);
        }

        // A/B: stale approvals in .claude/settings.local.json
        let settings_file = project_dir.join(".claude/settings.local.json");
        if let Ok(content) = fs::read_to_string(&settings_file)
            && let Ok(json) = serde_json::from_str::<serde_json::Value>(&content)
        {
            for (key, is_enabled) in [
                ("enabledMcpjsonServers", true),
                ("disabledMcpjsonServers", false),
            ] {
                let approvals: Vec<String> = json
                    .get(key)
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(|s| s.to_string()))
                            .collect()
                    })
                    .unwrap_or_default();
                for name in stale_names(&approvals, &live) {
                    let entry = StaleApproval {
                        file: settings_file.clone(),
                        name,
                    };
                    if is_enabled {
                        plan.enabled_removals.push(entry);
                    } else {
                        plan.disabled_removals.push(entry);
                    }
                }
            }
        }
    }

    plan.enabled_removals
        .sort_by(|a, b| a.file.cmp(&b.file).then(a.name.cmp(&b.name)));
    plan.disabled_removals
        .sort_by(|a, b| a.file.cmp(&b.file).then(a.name.cmp(&b.name)));
    plan.empty_mcp_json.sort();
    plan.dead_paths.sort();
    plan
}

/// Copy `file` to `file.bak` unless `no_backup`. Returns false on copy error.
fn backup_file(file: &Path, no_backup: bool) -> bool {
    if no_backup {
        return true;
    }
    let backup = file.with_extension(format!(
        "{}bak",
        file.extension()
            .map(|e| format!("{}.", e.to_string_lossy()))
            .unwrap_or_default()
    ));
    match fs::copy(file, &backup) {
        Ok(_) => true,
        Err(e) => {
            eprintln!("{}: {} ({})", "Backup failed".red(), file.display(), e);
            false
        }
    }
}

/// Remove `names` from `json[key]` when it is an array of strings. Leaves an empty
/// array in place (does not delete the key).
fn prune_array(json: &mut serde_json::Value, key: &str, names: &[String]) {
    if names.is_empty() {
        return;
    }
    if let Some(arr) = json.get_mut(key).and_then(|v| v.as_array_mut()) {
        arr.retain(|v| {
            v.as_str()
                .map(|s| !names.contains(&s.to_string()))
                .unwrap_or(true)
        });
    }
}

/// Remove `name` from the top-level `mcpServers` object. Returns true if a key was
/// actually removed.
fn remove_mcp_server_key(json: &mut serde_json::Value, name: &str) -> bool {
    json.get_mut("mcpServers")
        .and_then(|v| v.as_object_mut())
        .map(|m| m.remove(name).is_some())
        .unwrap_or(false)
}

fn mcp_prune_command(execute: bool, no_backup: bool) {
    let plan = compute_mcp_prune_plan();

    if plan.is_empty() {
        println!("{}", "Nothing to prune.".green());
        return;
    }

    let print_approvals = |title: &str, items: &[StaleApproval]| {
        if items.is_empty() {
            return;
        }
        println!();
        println!("{} ({})", title, items.len().to_string().yellow());
        for it in items {
            println!(
                "  {} {:<22} {}",
                "-".dimmed(),
                it.name.red(),
                shorten_path(&it.file.to_string_lossy()).dimmed()
            );
        }
    };

    print_approvals("Stale enabled approvals", &plan.enabled_removals);
    print_approvals("Stale disabled approvals", &plan.disabled_removals);

    if !plan.empty_mcp_json.is_empty() {
        println!();
        println!(
            "Empty .mcp.json files ({})",
            plan.empty_mcp_json.len().to_string().yellow()
        );
        for f in &plan.empty_mcp_json {
            println!(
                "  {} {}",
                "-".dimmed(),
                shorten_path(&f.to_string_lossy()).red()
            );
        }
    }

    if !plan.dead_paths.is_empty() {
        println!();
        println!(
            "Dead project paths ({})  {}",
            plan.dead_paths.len().to_string().yellow(),
            "-> run `cckit prune` to remove".dimmed()
        );
    }

    if !execute {
        println!();
        println!("Run with {} to apply.", "--execute".cyan());
        return;
    }

    println!();

    // Group approval removals by file so each file is rewritten once.
    use std::collections::BTreeMap;
    let mut by_file: BTreeMap<std::path::PathBuf, (Vec<String>, Vec<String>)> = BTreeMap::new();
    for it in &plan.enabled_removals {
        by_file
            .entry(it.file.clone())
            .or_default()
            .0
            .push(it.name.clone());
    }
    for it in &plan.disabled_removals {
        by_file
            .entry(it.file.clone())
            .or_default()
            .1
            .push(it.name.clone());
    }

    let mut changed = 0usize;
    for (file, (enabled, disabled)) in &by_file {
        let content = match fs::read_to_string(file) {
            Ok(c) => c,
            Err(_) => continue,
        };
        let mut json: serde_json::Value = match serde_json::from_str(&content) {
            Ok(v) => v,
            Err(_) => continue,
        };
        prune_array(&mut json, "enabledMcpjsonServers", enabled);
        prune_array(&mut json, "disabledMcpjsonServers", disabled);

        if !backup_file(file, no_backup) {
            continue;
        }
        match serde_json::to_string_pretty(&json) {
            Ok(s) => {
                if fs::write(file, s + "\n").is_ok() {
                    changed += 1;
                }
            }
            Err(e) => eprintln!("{}: {}", "Serialize failed".red(), e),
        }
    }

    let mut deleted = 0usize;
    for f in &plan.empty_mcp_json {
        if !backup_file(f, no_backup) {
            continue;
        }
        if fs::remove_file(f).is_ok() {
            deleted += 1;
        }
    }

    println!(
        "{} {} settings file(s) updated, {} empty .mcp.json removed.",
        "Done:".green(),
        changed,
        deleted
    );
    if !plan.dead_paths.is_empty() {
        println!(
            "{} {} dead project path(s) remain — run `cckit prune`.",
            "Note:".yellow(),
            plan.dead_paths.len()
        );
    }
}

#[derive(Debug)]
struct McpRemoveTarget {
    name: String,
    server_type: String,
    /// Display label, e.g. "project:~/foo" or "user".
    scope_label: String,
    /// One of: "global", "user", "project", "plugin".
    scope_class: String,
    /// Concrete file to edit for global/user/project; None for plugin.
    file: Option<std::path::PathBuf>,
    /// Plugin name when scope_class == "plugin".
    plugin: Option<String>,
}

/// Enumerate every MCP server that `remove` can act on (global/user/project) plus
/// plugin entries (reported only).
fn collect_mcp_remove_targets() -> Vec<McpRemoveTarget> {
    let mut targets = Vec::new();
    let home = match dirs::home_dir() {
        Some(h) => h,
        None => return targets,
    };

    // global: ~/.claude/.mcp.json
    let global_mcp = home.join(".claude/.mcp.json");
    if global_mcp.exists() {
        for s in parse_mcp_json(&global_mcp) {
            targets.push(McpRemoveTarget {
                name: s.name,
                server_type: s.server_type,
                scope_label: "global".to_string(),
                scope_class: "global".to_string(),
                file: Some(global_mcp.clone()),
                plugin: None,
            });
        }
    }

    // user: ~/.claude.json top-level mcpServers
    let user_config = home.join(".claude.json");
    if user_config.exists() {
        for s in parse_user_mcp_servers(&user_config) {
            targets.push(McpRemoveTarget {
                name: s.name,
                server_type: s.server_type,
                scope_label: "user".to_string(),
                scope_class: "user".to_string(),
                file: Some(user_config.clone()),
                plugin: None,
            });
        }
    }

    // plugin: reported only
    for (name, s) in &load_plugin_mcp_definitions() {
        let plugin_name = Path::new(&s.source)
            .parent()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "unknown".to_string());
        targets.push(McpRemoveTarget {
            name: name.clone(),
            server_type: s.server_type.clone(),
            scope_label: format!("plugin:{}", plugin_name),
            scope_class: "plugin".to_string(),
            file: None,
            plugin: Some(plugin_name),
        });
    }

    // project: each <dir>/.mcp.json
    let cckit_config = load_cckit_config();
    if let Ok(config) = load_claude_config()
        && let Some(projects) = config.projects
    {
        for project_path in projects.keys() {
            let dir = Path::new(project_path);
            let mcp_file = dir.join(".mcp.json");
            if !dir.exists() || !mcp_file.exists() {
                continue;
            }
            if is_path_disabled(project_path, &cckit_config.disable_paths) {
                continue;
            }
            let short = shorten_path(project_path);
            for s in parse_mcp_json(&mcp_file) {
                targets.push(McpRemoveTarget {
                    name: s.name,
                    server_type: s.server_type,
                    scope_label: format!("project:{}", short),
                    scope_class: "project".to_string(),
                    file: Some(mcp_file.clone()),
                    plugin: None,
                });
            }
        }
    }

    targets
}

/// One place an MCP server is defined, as `mcp show` reports it.
#[derive(Debug, serde::Serialize)]
struct McpShowDefinition {
    /// "global", "user", "local:<project>", "project:<project>" or "plugin:<name>".
    scope: String,
    file: String,
    /// Approval of a project `.mcp.json` server; None for every other scope.
    #[serde(skip_serializing_if = "Option::is_none")]
    approval: Option<String>,
    /// The server object as written, env/header values masked unless revealed.
    config: serde_json::Value,
}

#[derive(Debug, serde::Serialize)]
struct McpShowPermission {
    list: String,
    rule: String,
}

#[derive(Debug, serde::Serialize)]
struct McpShowReport {
    name: String,
    definitions: Vec<McpShowDefinition>,
    /// Projects where the `/mcp` toggle turned the server off (`disabledMcpServers`).
    disabled_in: Vec<String>,
    /// Projects where the `/mcp` toggle turned the server on (`enabledMcpServers`).
    enabled_in: Vec<String>,
    /// Rules in `~/.claude/settings.json` `permissions` naming this server's tools.
    permissions: Vec<McpShowPermission>,
}

/// Resolve the `mcp show` argument against known server names: an exact name wins,
/// otherwise a case-insensitive substring that matches exactly one name. `Err` carries
/// the candidates (empty when nothing matched).
fn resolve_mcp_name(
    names: &std::collections::BTreeSet<String>,
    query: &str,
) -> Result<String, Vec<String>> {
    if names.contains(query) {
        return Ok(query.to_string());
    }
    let q = query.to_lowercase();
    let hits: Vec<String> = names
        .iter()
        .filter(|n| n.to_lowercase().contains(&q))
        .cloned()
        .collect();
    match hits.len() {
        1 => Ok(hits.into_iter().next().unwrap()),
        _ => Err(hits),
    }
}

/// The server object for `name` in a `.mcp.json`-shaped file: under `mcpServers`, or at
/// the top level for the plugin format (the same rule `parse_mcp_json` reads by).
fn mcp_server_config(json: &serde_json::Value, name: &str) -> Option<serde_json::Value> {
    json.get("mcpServers")
        .and_then(|v| v.as_object())
        .or_else(|| json.as_object())
        .and_then(|m| m.get(name))
        .cloned()
}

/// Replace `env` and `headers` values with `***`. A value that is only a `${VAR}`
/// reference is kept: it names where the secret lives and holds none itself.
fn mask_mcp_config(config: &serde_json::Value, reveal: bool) -> serde_json::Value {
    let mut config = config.clone();
    if reveal {
        return config;
    }
    for key in ["env", "headers"] {
        if let Some(map) = config.get_mut(key).and_then(|v| v.as_object_mut()) {
            for value in map.values_mut() {
                let is_reference = value
                    .as_str()
                    .is_some_and(|s| s.starts_with("${") && s.ends_with('}'));
                if !is_reference {
                    *value = serde_json::Value::String("***".to_string());
                }
            }
        }
    }
    config
}

/// Whether a project `.mcp.json` server is approved, from the project's
/// `settings.local.json` / `settings.json` and the user settings. A rejection wins
/// over an approval, and a named approval over `enableAllProjectMcpServers`.
fn mcpjson_approval(settings: &[&serde_json::Value], name: &str) -> String {
    let listed = |key: &str| {
        settings.iter().any(|s| {
            s.get(key)
                .and_then(|v| v.as_array())
                .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some(name)))
        })
    };
    if listed("disabledMcpjsonServers") {
        "rejected".to_string()
    } else if listed("enabledMcpjsonServers") {
        "approved".to_string()
    } else if settings.iter().any(|s| {
        s.get("enableAllProjectMcpServers")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    }) {
        "approved (enableAllProjectMcpServers)".to_string()
    } else {
        "pending".to_string()
    }
}

/// Tool-name prefix Claude Code gives a server's tools: `mcp__<name>` or
/// `mcp__plugin_<plugin>_<name>`, with characters outside `[A-Za-z0-9_-]` turned into `_`.
fn mcp_tool_prefix(name: &str, plugin: Option<&str>) -> String {
    let raw = match plugin {
        Some(p) => format!("plugin_{}_{}", p, name),
        None => name.to_string(),
    };
    let normalized: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("mcp__{}", normalized)
}

/// Permission rules (`allow` / `ask` / `deny`) that name a tool under one of `prefixes`.
fn mcp_permission_rules(
    settings: &serde_json::Value,
    prefixes: &[String],
) -> Vec<McpShowPermission> {
    let mut rules = Vec::new();
    for list in ["allow", "ask", "deny"] {
        let entries = settings
            .get("permissions")
            .and_then(|p| p.get(list))
            .and_then(|v| v.as_array());
        for rule in entries.into_iter().flatten().filter_map(|v| v.as_str()) {
            if prefixes
                .iter()
                .any(|p| rule == p || rule.starts_with(&format!("{}__", p)))
            {
                rules.push(McpShowPermission {
                    list: list.to_string(),
                    rule: rule.to_string(),
                });
            }
        }
    }
    rules
}

fn read_json_file(path: &Path) -> Option<serde_json::Value> {
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

/// Gather everything `mcp show` reports about `query`, or the candidate names when it
/// does not resolve to exactly one server.
fn build_mcp_show_report(query: &str, reveal: bool) -> Result<McpShowReport, Vec<String>> {
    let home = dirs::home_dir().expect("Could not find home directory");
    let cckit_config = load_cckit_config();
    let claude_json = read_json_file(&home.join(".claude.json"));
    let user_settings = read_json_file(&home.join(".claude/settings.json"));

    // Projects Claude Code knows about that still exist and are not disabled in cckit.
    let projects: Vec<(&String, &serde_json::Value)> = claude_json
        .as_ref()
        .and_then(|j| j.get("projects"))
        .and_then(|v| v.as_object())
        .map(|m| {
            m.iter()
                .filter(|(path, _)| {
                    Path::new(path.as_str()).exists()
                        && !is_path_disabled(path, &cckit_config.disable_paths)
                })
                .collect()
        })
        .unwrap_or_default();

    let targets = collect_mcp_remove_targets();
    let mut names: std::collections::BTreeSet<String> =
        targets.iter().map(|t| t.name.clone()).collect();
    // Local scope (`claude mcp add -s local`): ~/.claude.json projects[path].mcpServers.
    for (_, project) in &projects {
        if let Some(local) = project.get("mcpServers").and_then(|v| v.as_object()) {
            names.extend(local.keys().cloned());
        }
    }
    let name = resolve_mcp_name(&names, query)?;

    let plugin_defs = load_plugin_mcp_definitions();
    let mut definitions = Vec::new();
    // Keys `/mcp` records toggles under, and tool-name prefixes permissions are written with.
    let mut toggle_keys: Vec<String> = Vec::new();
    let mut prefixes: Vec<String> = Vec::new();

    for t in targets.iter().filter(|t| t.name == name) {
        let file = match (&t.file, &t.plugin) {
            (Some(f), _) => f.clone(),
            (None, Some(_)) => match plugin_defs.get(&name) {
                Some(info) => std::path::PathBuf::from(&info.source),
                None => continue,
            },
            (None, None) => continue,
        };
        let config = read_json_file(&file)
            .and_then(|j| mcp_server_config(&j, &name))
            .unwrap_or(serde_json::Value::Null);
        let approval = (t.scope_class == "project").then(|| {
            let dir = file.parent().unwrap_or(Path::new("/"));
            let project_settings: Vec<serde_json::Value> = [
                dir.join(".claude/settings.local.json"),
                dir.join(".claude/settings.json"),
            ]
            .iter()
            .filter_map(|p| read_json_file(p))
            .collect();
            let mut settings: Vec<&serde_json::Value> = project_settings.iter().collect();
            settings.extend(user_settings.as_ref());
            mcpjson_approval(&settings, &name)
        });
        let (toggle_key, prefix) = match &t.plugin {
            Some(p) => (
                format!("plugin:{}:{}", p, name),
                mcp_tool_prefix(&name, Some(p)),
            ),
            None => (name.clone(), mcp_tool_prefix(&name, None)),
        };
        toggle_keys.push(toggle_key);
        prefixes.push(prefix);
        definitions.push(McpShowDefinition {
            scope: t.scope_label.clone(),
            file: file.to_string_lossy().to_string(),
            approval,
            config: mask_mcp_config(&config, reveal),
        });
    }

    for (path, project) in &projects {
        if let Some(config) = project.get("mcpServers").and_then(|m| m.get(&name)) {
            toggle_keys.push(name.clone());
            prefixes.push(mcp_tool_prefix(&name, None));
            definitions.push(McpShowDefinition {
                scope: format!("local:{}", shorten_path(path)),
                file: home.join(".claude.json").to_string_lossy().to_string(),
                approval: None,
                config: mask_mcp_config(config, reveal),
            });
        }
    }
    toggle_keys.sort();
    toggle_keys.dedup();
    prefixes.sort();
    prefixes.dedup();

    let toggled_in = |key: &str| -> Vec<String> {
        let mut paths: Vec<String> = projects
            .iter()
            .filter(|(_, project)| {
                project
                    .get(key)
                    .and_then(|v| v.as_array())
                    .is_some_and(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str())
                            .any(|s| toggle_keys.iter().any(|k| k == s))
                    })
            })
            .map(|(path, _)| path.to_string())
            .collect();
        paths.sort();
        paths
    };

    Ok(McpShowReport {
        disabled_in: toggled_in("disabledMcpServers"),
        enabled_in: toggled_in("enabledMcpServers"),
        permissions: user_settings
            .as_ref()
            .map(|s| mcp_permission_rules(s, &prefixes))
            .unwrap_or_default(),
        name,
        definitions,
    })
}

/// Render a server object as aligned `key  value` lines, folding `args` into `command`.
fn mcp_config_lines(config: &serde_json::Value) -> Vec<(String, String)> {
    let Some(obj) = config.as_object() else {
        return vec![("config".to_string(), config.to_string())];
    };
    let join_args = |v: &serde_json::Value| -> String {
        v.as_array()
            .map(|arr| {
                arr.iter()
                    .map(|a| match a.as_str() {
                        Some(s) if s.is_empty() || s.contains(char::is_whitespace) => {
                            format!("'{}'", s)
                        }
                        Some(s) => s.to_string(),
                        None => a.to_string(),
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_else(|| v.to_string())
    };
    let mut lines = Vec::new();
    for (key, value) in obj {
        if key == "args" && obj.contains_key("command") {
            continue;
        }
        match value {
            serde_json::Value::String(s) if key == "command" => {
                let line = match obj.get("args") {
                    Some(args) => format!("{} {}", s, join_args(args)).trim_end().to_string(),
                    None => s.clone(),
                };
                lines.push((key.clone(), line));
            }
            serde_json::Value::String(s) => lines.push((key.clone(), s.clone())),
            serde_json::Value::Array(_) => lines.push((key.clone(), join_args(value))),
            serde_json::Value::Object(map) if map.is_empty() => {
                lines.push((key.clone(), "{}".to_string()))
            }
            serde_json::Value::Object(map) => {
                for (i, (k, v)) in map.iter().enumerate() {
                    let v = v
                        .as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| v.to_string());
                    let label = if i == 0 { key.clone() } else { String::new() };
                    lines.push((label, format!("{}={}", k, v)));
                }
            }
            other => lines.push((key.clone(), other.to_string())),
        }
    }
    lines
}

fn mcp_show_command(query: &str, json: bool, reveal: bool) {
    let report = match build_mcp_show_report(query, reveal) {
        Ok(r) => r,
        Err(candidates) if candidates.is_empty() => {
            eprintln!("{} \"{}\"", "No MCP server matches".red(), query);
            std::process::exit(1);
        }
        Err(candidates) => {
            eprintln!(
                "\"{}\" matches {} MCP servers; give one of:",
                query,
                candidates.len()
            );
            for c in &candidates {
                eprintln!("  {}", c.bright_cyan());
            }
            std::process::exit(1);
        }
    };

    if json {
        match serde_json::to_string_pretty(&report) {
            Ok(s) => println!("{}", s),
            Err(e) => {
                eprintln!("{}: {}", "Serialize failed".red(), e);
                std::process::exit(1);
            }
        }
        return;
    }

    println!(
        "{}  {}\n",
        report.name.bright_cyan().bold(),
        format!("{} definition(s)", report.definitions.len()).dimmed()
    );
    for def in &report.definitions {
        let header = format!("── {} ", def.scope);
        let pad_len = 50usize.saturating_sub(header.chars().count());
        println!("{}{}", header.bold(), "─".repeat(pad_len));
        let mut lines = vec![("file".to_string(), shorten_path(&def.file))];
        if let Some(approval) = &def.approval {
            lines.push(("approval".to_string(), approval.clone()));
        }
        lines.extend(mcp_config_lines(&def.config));
        let width = lines.iter().map(|(k, _)| k.len()).max().unwrap_or(4);
        for (key, value) in &lines {
            let value = match key.as_str() {
                "approval" if value == "pending" || value == "rejected" => {
                    value.yellow().to_string()
                }
                "approval" => value.green().to_string(),
                "file" => value.dimmed().to_string(),
                _ => value.clone(),
            };
            println!("  {:<width$}  {}", key.dimmed(), value, width = width);
        }
        println!();
    }

    let header = "── status ";
    println!(
        "{}{}",
        header.bold(),
        "─".repeat(50usize.saturating_sub(header.chars().count()))
    );
    let mut any = false;
    for (label, paths) in [
        ("/mcp disabled in", &report.disabled_in),
        ("/mcp enabled in", &report.enabled_in),
    ] {
        for (i, path) in paths.iter().enumerate() {
            let label = if i == 0 { label } else { "" };
            println!("  {:<16}  {}", label.dimmed(), shorten_path(path));
            any = true;
        }
    }
    for (i, p) in report.permissions.iter().enumerate() {
        let label = if i == 0 { "permissions" } else { "" };
        let list = match p.list.as_str() {
            "deny" => p.list.red().to_string(),
            "ask" => p.list.yellow().to_string(),
            _ => p.list.green().to_string(),
        };
        println!("  {:<16}  {:<5}  {}", label.dimmed(), list, p.rule);
        any = true;
    }
    if !any {
        println!(
            "  {}",
            "no /mcp toggles or permission rules in ~/.claude/settings.json".dimmed()
        );
    }
    if !reveal
        && report.definitions.iter().any(|d| {
            ["env", "headers"].iter().any(|k| {
                d.config
                    .get(k)
                    .is_some_and(|v| v.as_object().is_some_and(|m| !m.is_empty()))
            })
        })
    {
        println!(
            "\n{}",
            "env/header values are masked; --reveal prints them.".dimmed()
        );
    }
}

fn mcp_remove_command(
    filter: Option<String>,
    scope: Option<String>,
    execute: bool,
    no_backup: bool,
) {
    let mut targets = collect_mcp_remove_targets();

    if let Some(ref f) = filter {
        let fl = f.to_lowercase();
        targets.retain(|t| t.name.to_lowercase().contains(&fl));
    }
    if let Some(ref s) = scope {
        targets.retain(|t| &t.scope_class == s);
    }

    if targets.is_empty() {
        println!("{}", "No matching MCP servers.".dimmed());
        return;
    }

    let removable = targets.iter().filter(|t| t.file.is_some()).count();
    match &filter {
        Some(f) => println!(
            "{} entries match \"{}\" (will remove)\n",
            removable.to_string().cyan(),
            f
        ),
        None => println!("{} entries (will remove)\n", removable.to_string().cyan()),
    }

    // Sections in a stable order.
    for (label, class) in [
        ("Global", "global"),
        ("User", "user"),
        ("Project", "project"),
        ("Plugin", "plugin"),
    ] {
        let mut section: Vec<&McpRemoveTarget> =
            targets.iter().filter(|t| t.scope_class == class).collect();
        // Sort by server name, then by file path for a stable order.
        section.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.file.cmp(&b.file)));
        if section.is_empty() {
            continue;
        }
        if class == "plugin" {
            println!(
                "{} ({})  {}",
                "Plugin".bold(),
                section.len(),
                "[skipped]".yellow()
            );
            for t in &section {
                println!(
                    "  {} {:<14} -> run `claude plugin uninstall {}`",
                    "-".dimmed(),
                    t.name.bright_cyan(),
                    t.plugin.clone().unwrap_or_default()
                );
            }
            println!();
            continue;
        }
        println!("{} ({})", label.bold(), section.len());
        for t in &section {
            let loc = t
                .file
                .as_ref()
                .map(|p| shorten_path(&p.to_string_lossy()))
                .unwrap_or_default();
            println!(
                "  {} {} {}   {}",
                "-".dimmed(),
                t.name.bright_cyan(),
                format!("({})", t.server_type).dimmed(),
                loc.dimmed()
            );
        }
        println!();
    }

    println!(
        "{}",
        "Note: local-scope servers are handled by `claude mcp remove -s local`.".dimmed()
    );

    let has_project = targets.iter().any(|t| t.scope_class == "project");
    if has_project {
        println!(
            "{}",
            "Note: matching project approvals (enabledMcpjsonServers) will also be cleaned."
                .dimmed()
        );
    }

    if !execute {
        println!();
        println!("Run with {} to remove.", "--execute".cyan());
        return;
    }

    // Group removable targets by file.
    use std::collections::BTreeMap;
    let mut by_file: BTreeMap<std::path::PathBuf, Vec<String>> = BTreeMap::new();
    for t in &targets {
        if let Some(file) = &t.file {
            by_file
                .entry(file.clone())
                .or_default()
                .push(t.name.clone());
        }
    }

    let mut removed = 0usize;
    let mut files_changed = 0usize;
    let mut deleted = 0usize;
    for (file, names) in &by_file {
        let content = match fs::read_to_string(file) {
            Ok(c) => c,
            Err(_) => continue,
        };
        let mut json: serde_json::Value = match serde_json::from_str(&content) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let mut local_removed = 0usize;
        for name in names {
            if remove_mcp_server_key(&mut json, name) {
                local_removed += 1;
            }
        }
        if local_removed == 0 {
            continue;
        }
        if !backup_file(file, no_backup) {
            continue;
        }
        // Delete only .mcp.json files that became empty; never delete ~/.claude.json.
        let is_dot_mcp = file.to_string_lossy().ends_with(".mcp.json");
        if is_dot_mcp && is_empty_mcp_json(&json) {
            if fs::remove_file(file).is_ok() {
                deleted += 1;
                removed += local_removed;
                files_changed += 1;
            }
            continue;
        }
        match serde_json::to_string_pretty(&json) {
            Ok(s) => {
                if fs::write(file, s + "\n").is_ok() {
                    removed += local_removed;
                    files_changed += 1;
                }
            }
            Err(e) => eprintln!("{}: {}", "Serialize failed".red(), e),
        }
    }

    // Also strip the removed server names from each project's approval lists so no
    // stale (local) phantom remains. Reuses prune_array; approvals live in
    // <project>/.claude/settings.local.json (sibling of the project .mcp.json).
    let mut proj_approvals: BTreeMap<std::path::PathBuf, Vec<String>> = BTreeMap::new();
    for t in &targets {
        if t.scope_class == "project"
            && let Some(file) = &t.file
            && let Some(dir) = file.parent()
        {
            proj_approvals
                .entry(dir.join(".claude/settings.local.json"))
                .or_default()
                .push(t.name.clone());
        }
    }
    let mut approvals_cleaned = 0usize;
    for (settings, names) in &proj_approvals {
        let content = match fs::read_to_string(settings) {
            Ok(c) => c,
            Err(_) => continue,
        };
        let mut json: serde_json::Value = match serde_json::from_str(&content) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let before = json.clone();
        prune_array(&mut json, "enabledMcpjsonServers", names);
        prune_array(&mut json, "disabledMcpjsonServers", names);
        if json == before {
            continue; // nothing to clean in this file
        }
        if !backup_file(settings, no_backup) {
            continue;
        }
        if let Ok(s) = serde_json::to_string_pretty(&json)
            && fs::write(settings, s + "\n").is_ok()
        {
            approvals_cleaned += 1;
        }
    }

    let plugin_skipped = targets.iter().filter(|t| t.scope_class == "plugin").count();
    println!();
    println!(
        "{} removed {} entr(ies) from {} file(s), {} empty .mcp.json deleted, {} approval file(s) cleaned, {} plugin skipped.",
        "Done:".green(),
        removed,
        files_changed,
        deleted,
        approvals_cleaned,
        plugin_skipped
    );
}

fn select_mcp(servers: &[McpSource], filter: Option<&str>) -> Option<usize> {
    let max_name_len = servers
        .iter()
        .map(|s| s.server_name.len())
        .max()
        .unwrap_or(0);

    select_from_list(
        servers,
        SelectionConfig {
            filter,
            fzf_header: "Select an MCP server to copy",
            empty_message: "No MCP servers found.",
            count_label: "MCP servers",
            prompt: "Select MCP server number (or 'q' to quit): ",
        },
        |i, server| {
            let cmd = server
                .info
                .command
                .as_ref()
                .map(|c| truncate_str(c, 40))
                .unwrap_or_default();
            format!(
                "{}\t{}\t[{}]\t({}) {}",
                i, server.server_name, server.project_display, server.info.server_type, cmd
            )
        },
        |i, server| {
            let cmd = server
                .info
                .command
                .as_ref()
                .map(|c| format!(" {}", truncate_str(c, 40).dimmed()))
                .unwrap_or_default();
            format!(
                "  {:>3}) {:<width$} {} {}{}",
                (i + 1).to_string().cyan(),
                server.server_name.bright_blue(),
                format!("[{}]", server.project_display).dimmed(),
                format!("({})", server.info.server_type).dimmed(),
                cmd,
                width = max_name_len
            )
        },
    )
}

fn mcp_copy_command(
    filter: Option<String>,
    from: Option<String>,
    name: Option<String>,
    force: bool,
) {
    let mut servers = collect_all_mcp_servers(from.as_deref());

    if name.is_some()
        && let Some(ref pattern) = filter
    {
        servers.retain(|s| s.server_name.contains(pattern.as_str()));
    }

    if servers.is_empty() {
        println!("{}", "No MCP servers found.".yellow());
        return;
    }

    let selected = if let Some(ref server_name) = name {
        match servers.iter().position(|s| s.server_name == *server_name) {
            Some(idx) => idx,
            None => {
                eprintln!("{}: MCP server '{}' not found", "Error".red(), server_name);
                std::process::exit(1);
            }
        }
    } else {
        match select_mcp(&servers, filter.as_deref()) {
            Some(idx) => idx,
            None => {
                println!("Cancelled.");
                return;
            }
        }
    };

    let server = &servers[selected];

    // Read or create .mcp.json
    let cwd = std::env::current_dir().expect("Could not determine current directory");
    let mcp_path = cwd.join(".mcp.json");

    let mut mcp_json: serde_json::Value = if mcp_path.exists() {
        match fs::read_to_string(&mcp_path) {
            Ok(content) => serde_json::from_str(&content)
                .unwrap_or_else(|_| serde_json::json!({"mcpServers": {}})),
            Err(_) => serde_json::json!({"mcpServers": {}}),
        }
    } else {
        serde_json::json!({"mcpServers": {}})
    };

    // Check for conflicts
    let mcp_servers = mcp_json.as_object_mut().and_then(|o| {
        o.entry("mcpServers")
            .or_insert_with(|| serde_json::json!({}))
            .as_object_mut()
    });

    let mcp_servers = match mcp_servers {
        Some(s) => s,
        None => {
            eprintln!("{}: invalid .mcp.json structure", "Error".red());
            std::process::exit(1);
        }
    };

    if mcp_servers.contains_key(&server.server_name) && !force {
        use std::io::{self, BufRead, Write};
        eprintln!(
            "{}: MCP server '{}' already exists in .mcp.json",
            "Warning".yellow(),
            server.server_name
        );
        print!("{}", "Overwrite? (y/N): ".bold());
        io::stdout().flush().ok();

        let stdin = io::stdin();
        let line = stdin
            .lock()
            .lines()
            .next()
            .and_then(|r| r.ok())
            .unwrap_or_default();
        if line.trim().to_lowercase() != "y" {
            println!("Cancelled.");
            return;
        }
    }

    mcp_servers.insert(server.server_name.clone(), server.config.clone());

    // Write back
    println!(
        "Adding MCP server '{}' from {} ...",
        server.server_name.bright_blue(),
        server.project_display.dimmed()
    );

    let output = serde_json::to_string_pretty(&mcp_json).expect("Failed to serialize JSON");
    match fs::write(&mcp_path, format!("{}\n", output)) {
        Ok(_) => {
            println!(
                "{} Added '{}' to .mcp.json",
                "Done!".green().bold(),
                server.server_name.bright_blue()
            );
        }
        Err(e) => {
            eprintln!("{}: {}", "Error writing .mcp.json".red(), e);
            std::process::exit(1);
        }
    }
}

fn scan_plugins(claude_dir: &Path) -> Vec<PluginInfo> {
    let plugins_file = claude_dir.join("plugins/installed_plugins.json");
    let mut plugins = Vec::new();

    if !plugins_file.exists() {
        return plugins;
    }

    let content = match fs::read_to_string(&plugins_file) {
        Ok(c) => c,
        Err(_) => return plugins,
    };

    let installed: InstalledPlugins = match serde_json::from_str(&content) {
        Ok(p) => p,
        Err(_) => return plugins,
    };

    for (plugin_id, installs) in installed.plugins {
        if let Some(install) = installs.first() {
            let plugin_path = Path::new(&install.install_path);
            let skills = scan_skills(plugin_path);
            let agents = scan_agents(plugin_path);

            plugins.push(PluginInfo {
                name: plugin_id,
                version: install.version.clone(),
                skills,
                agents,
            });
        }
    }

    plugins.sort_by(|a, b| a.name.cmp(&b.name));
    plugins
}

fn get_global_info() -> ProjectInfo {
    let home = dirs::home_dir().expect("Could not find home directory");
    let claude_dir = home.join(".claude");

    let skills = scan_skills(&claude_dir);
    let agents = scan_agents(&claude_dir);
    let commands = scan_commands(&claude_dir);
    let plugins = scan_plugins(&claude_dir);
    // Include plugin MCP servers as global MCP servers
    let mcp_servers: Vec<McpServerInfo> = load_plugin_mcp_definitions().into_values().collect();

    ProjectInfo {
        path: "~/.claude (global)".to_string(),
        skills,
        agents,
        commands,
        plugins,
        mcp_servers,
        exists: claude_dir.exists(),
    }
}

fn get_project_info(project_path: &str) -> ProjectInfo {
    let path = Path::new(project_path);
    let exists = path.exists();
    let claude_dir = path.join(".claude");

    let (skills, agents, commands) = if claude_dir.exists() {
        (
            scan_skills(&claude_dir),
            scan_agents(&claude_dir),
            scan_commands(&claude_dir),
        )
    } else {
        (Vec::new(), Vec::new(), Vec::new())
    };

    let mcp_servers = scan_mcp_servers(path);

    ProjectInfo {
        path: project_path.to_string(),
        skills,
        agents,
        commands,
        plugins: Vec::new(),
        mcp_servers,
        exists,
    }
}

fn get_git_remote_url(project_path: &str) -> Option<String> {
    let output = Command::new("git")
        .args(["remote", "get-url", "origin"])
        .current_dir(project_path)
        .output()
        .ok()?;

    if output.status.success() {
        let url = String::from_utf8_lossy(&output.stdout).trim().to_string();
        Some(normalize_git_url(&url))
    } else {
        None
    }
}

fn normalize_git_url(url: &str) -> String {
    let url = url.to_lowercase();
    let url = url.strip_suffix(".git").unwrap_or(&url);
    url.to_string()
}

fn load_claude_config() -> Result<ClaudeConfig, Box<dyn std::error::Error>> {
    let home = dirs::home_dir().ok_or("Could not find home directory")?;
    let config_path = home.join(".claude.json");
    let content = fs::read_to_string(&config_path)?;
    let config: ClaudeConfig = serde_json::from_str(&content)?;
    Ok(config)
}

fn load_cckit_config() -> ClamonConfig {
    // Priority: ./config.toml > ~/.config/cckit/config.toml (XDG) >
    //           platform config dir (macOS: ~/Library/Application Support/cckit)
    let candidates = [
        std::env::current_dir().ok().map(|p| p.join("config.toml")),
        dirs::home_dir().map(|p| p.join(".config/cckit/config.toml")),
        dirs::config_dir().map(|p| p.join("cckit/config.toml")),
    ];

    for candidate in candidates.into_iter().flatten() {
        if candidate.exists()
            && let Ok(content) = fs::read_to_string(&candidate)
            && let Ok(config) = toml::from_str(&content)
        {
            return config;
        }
    }
    ClamonConfig::default()
}

fn shorten_path(path: &str) -> String {
    if let Some(home) = dirs::home_dir() {
        let home_str = home.to_string_lossy();
        if path.starts_with(home_str.as_ref()) {
            return path.replacen(home_str.as_ref(), "~", 1);
        }
    }
    path.to_string()
}

/// Expand a leading `~/` in a config pattern to the home directory. Patterns without
/// a leading `~/` are returned unchanged.
fn expand_tilde(pattern: &str) -> String {
    if let Some(rest) = pattern.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return format!("{}/{}", home.to_string_lossy(), rest);
    }
    pattern.to_string()
}

fn is_path_disabled(path: &str, disable_paths: &[String]) -> bool {
    for pattern in disable_paths {
        let expanded = expand_tilde(pattern);
        let pattern = expanded.as_str();
        if pattern.contains('*') || pattern.contains('?') {
            // Glob pattern matching
            if let Ok(glob_pattern) = glob::Pattern::new(pattern)
                && glob_pattern.matches(path)
            {
                return true;
            }
        } else {
            // Prefix matching
            if path.starts_with(pattern) {
                return true;
            }
        }
    }
    false
}

/// Whether a skill is excluded by the `skill_stale_exclude` config patterns.
///
/// Every pattern is a glob, matched against the skill's name keys (`keys`: the directory
/// name plus the frontmatter `name`) and against the skill directory path. A glob with no
/// wildcards matches exactly, so a bare skill name works as-is and never swallows a
/// neighbour (`git` does not match `github-helper`). A leading `~/` expands; a pattern
/// that is not absolute may match anywhere in the path, so `github.com/kiicorp/**`
/// excludes every skill under that org.
fn is_skill_excluded(dir: &Path, keys: &[String], patterns: &[String]) -> bool {
    let path = dir.to_string_lossy();
    patterns.iter().any(|pattern| {
        let expanded = expand_tilde(pattern);
        if let Ok(p) = glob::Pattern::new(&expanded)
            && keys.iter().any(|k| p.matches(k))
        {
            return true;
        }
        let anchored = if expanded.starts_with('/') {
            expanded
        } else {
            format!("**/{}", expanded)
        };
        glob::Pattern::new(&anchored)
            .map(|p| p.matches(&path))
            .unwrap_or(false)
    })
}

/// Whether an MCP server is excluded by the `mcp_dupes_exclude` config patterns.
///
/// Every pattern is a glob matched against the server name. A glob with no wildcards
/// matches exactly.
fn is_mcp_dupe_excluded(name: &str, patterns: &[String]) -> bool {
    patterns.iter().any(|pattern| {
        glob::Pattern::new(pattern)
            .map(|p| p.matches(name))
            .unwrap_or(false)
    })
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() > max_chars {
        format!("{}...", chars[..max_chars].iter().collect::<String>())
    } else {
        s.to_string()
    }
}

fn print_skills(skills: &[SkillInfo], indent: &str) {
    if skills.is_empty() {
        return;
    }
    println!("{}{}:", indent, "Skills".yellow());
    for skill in skills {
        let desc = skill
            .description
            .as_ref()
            .map(|d| format!(" - {}", truncate_str(d, 57).dimmed()))
            .unwrap_or_default();
        println!(
            "{}  {} {}{}",
            indent,
            "-".dimmed(),
            skill.name.green(),
            desc
        );
    }
}

fn print_agents(agents: &[AgentInfo], indent: &str) {
    if agents.is_empty() {
        return;
    }
    println!("{}{}:", indent, "Agents".blue());
    for agent in agents {
        let desc = agent
            .description
            .as_ref()
            .map(|d| format!(" - {}", truncate_str(d, 57).dimmed()))
            .unwrap_or_default();
        println!("{}  {} {}{}", indent, "-".dimmed(), agent.name.cyan(), desc);
    }
}

fn print_commands(commands: &[CommandInfo], indent: &str) {
    if commands.is_empty() {
        return;
    }
    println!("{}{}:", indent, "Commands".yellow());
    for cmd in commands {
        let desc = cmd
            .description
            .as_ref()
            .map(|d| format!(" - {}", truncate_str(d, 57).dimmed()))
            .unwrap_or_default();
        println!(
            "{}  {} /{}{}",
            indent,
            "-".dimmed(),
            cmd.name.yellow(),
            desc
        );
    }
}

fn print_project(info: &ProjectInfo, opts: &LsOptions) {
    let status = if info.exists {
        "".to_string()
    } else {
        " (not found)".red().to_string()
    };

    println!("{}{}", info.path.bold(), status);

    if !opts.no_skills {
        print_skills(&info.skills, "  ");
    }
    if !opts.no_agents {
        print_agents(&info.agents, "  ");
    }
    if !opts.no_commands {
        print_commands(&info.commands, "  ");
    }

    if !info.plugins.is_empty() {
        println!("  {}:", "Plugins".magenta());
        for plugin in &info.plugins {
            println!(
                "    {} {} {}",
                "-".dimmed(),
                plugin.name.magenta(),
                format!("({})", plugin.version).dimmed()
            );
            if !opts.no_skills {
                print_skills(&plugin.skills, "      ");
            }
            if !opts.no_agents {
                print_agents(&plugin.agents, "      ");
            }
        }
    }

    if !opts.no_mcp && !info.mcp_servers.is_empty() {
        println!("  {}:", "MCP Servers".bright_blue());
        for server in &info.mcp_servers {
            let cmd = server
                .command
                .as_ref()
                .map(|c| format!(" - {}", c.dimmed()))
                .unwrap_or_default();
            let source = format!("from {}", shorten_path(&server.source)).dimmed();
            println!(
                "    {} {} {}{} {}",
                "-".dimmed(),
                server.name.bright_blue(),
                format!("({})", server.server_type).dimmed(),
                cmd,
                source
            );
        }
    }

    println!();
}

fn run_sync(execute: bool) {
    let storage = monitor::storage::Storage::new();

    let stale_sessions = match storage.find_stale_sessions() {
        Ok(sessions) => sessions,
        Err(e) => {
            eprintln!("{}: {}", "Error reading sessions".red(), e);
            std::process::exit(1);
        }
    };

    if stale_sessions.is_empty() {
        println!("{}", "All sessions are valid. Nothing to sync.".green());
        return;
    }

    println!(
        "Found {} stale sessions (TTY gone or no claude process):",
        stale_sessions.len().to_string().yellow()
    );

    for (key, session) in &stale_sessions {
        println!(
            "  {} {} {} ({})",
            "-".dimmed(),
            session.cwd.red(),
            session.tty.dimmed(),
            key.dimmed()
        );
    }

    if !execute {
        println!();
        println!("Run with {} to remove these sessions.", "--execute".cyan());
        return;
    }

    match storage.sync_sessions() {
        Ok(removed) => {
            println!();
            println!(
                "{} {} stale sessions from sessions.json",
                "Removed".green(),
                removed.len().to_string().yellow()
            );
        }
        Err(e) => {
            eprintln!("{}: {}", "Error syncing sessions".red(), e);
            std::process::exit(1);
        }
    }
}

fn get_file_info(path: &Path) -> String {
    if path.exists() {
        let metadata = fs::metadata(path);
        match metadata {
            Ok(m) => {
                let size = m.len();
                let modified = m
                    .modified()
                    .ok()
                    .map(|t| {
                        let datetime: chrono::DateTime<chrono::Local> = t.into();
                        datetime.format("%Y-%m-%d %H:%M:%S").to_string()
                    })
                    .unwrap_or_else(|| "unknown".to_string());
                format!(
                    "{} ({} bytes, modified: {})",
                    "exists".green(),
                    size,
                    modified
                )
            }
            Err(_) => format!("{}", "exists (no metadata)".green()),
        }
    } else {
        format!("{}", "not found".red())
    }
}

fn value_type_label(v: &serde_json::Value) -> &'static str {
    match v {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "bool",
        serde_json::Value::Number(_) => "number",
        serde_json::Value::String(_) => "string",
        serde_json::Value::Array(_) => "array",
        serde_json::Value::Object(_) => "object",
    }
}

fn value_preview(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Null => "null".to_string(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::String(s) => {
            if s.len() > 60 {
                format!("\"{}...\" ({} chars)", &s[..57], s.len())
            } else {
                format!("\"{}\"", s)
            }
        }
        serde_json::Value::Array(a) => format!("[{} items]", a.len()),
        serde_json::Value::Object(o) => format!("{{{} keys}}", o.len()),
    }
}

fn claude_json_key_description(key: &str) -> Option<&'static str> {
    Some(match key {
        "autoUpdaterStatus" => "Auto-updater state",
        "autoUpdates" => "Enable auto-updates",
        "cachedChromeExtensionInstalled" => "Chrome extension detected",
        "cachedDynamicConfigs" => "Statsig dynamic configs cache",
        "cachedGrowthBookFeatures" => "Growth/feature flags cache",
        "cachedStatsigGates" => "Statsig feature gates cache",
        "changelogLastFetched" => "Last changelog fetch timestamp",
        "claudeCodeFirstTokenDate" => "First API token date",
        "claudeMaxTier" => "Max subscription tier",
        "clientDataCache" => "Client data cache",
        "fallbackAvailableWarningThreshold" => "Fallback warning threshold",
        "feedbackSurveyState" => "Feedback survey state",
        "firstStartTime" => "First startup timestamp",
        "githubActionSetupCount" => "GitHub Actions setup count",
        "githubRepoPaths" => "GitHub repo path mappings",
        "groveConfigCache" => "Grove config cache",
        "hasAcknowledgedCostThreshold" => "Cost threshold acknowledged",
        "hasAvailableMaxSubscription" => "Max subscription available",
        "hasAvailableSubscription" => "Subscription available",
        "hasCompletedOnboarding" => "Onboarding completed",
        "hasIdeOnboardingBeenShown" => "IDE onboarding shown",
        "hasOpusPlanDefault" => "Opus as default plan model",
        "hasSeenStashHint" => "Stash hint seen",
        "hasSeenTasksHint" => "Tasks hint seen",
        "hasShownOpus45Notice" => "Opus 4.5 notice shown",
        "hasShownOpus46Notice" => "Opus 4.6 notice shown",
        "hasUsedBackslashReturn" => "Used backslash-return",
        "hasVisitedPasses" => "Visited passes page",
        "installMethod" => "Installation method",
        "isQualifiedForDataSharing" => "Data sharing qualification",
        "iterm2BackupPath" => "iTerm2 config backup path",
        "iterm2SetupInProgress" => "iTerm2 setup in progress",
        "lastOnboardingVersion" => "Last onboarding version",
        "lastPlanModeUse" => "Last plan mode usage timestamp",
        "lastReleaseNotesSeen" => "Last release notes seen",
        "lspRecommendationIgnoredCount" => "LSP recommendation ignored count",
        "maxSubscriptionNoticeCount" => "Max subscription notice count",
        "mcpServers" => "MCP server configurations",
        "memoryUsageCount" => "/memory command usage count",
        "numStartups" => "Total startup count",
        "oauthAccount" => "OAuth account info",
        "officialMarketplaceAutoInstallAttempted" => "Marketplace auto-install attempted",
        "officialMarketplaceAutoInstalled" => "Marketplace auto-installed",
        "opus45MigrationComplete" => "Opus 4.5 migration done",
        "opus46FeedSeenCount" => "Opus 4.6 feed seen count",
        "opusProMigrationComplete" => "Opus Pro migration done",
        "passesEligibilityCache" => "Passes eligibility cache",
        "passesLastSeenRemaining" => "Passes remaining count",
        "passesUpsellSeenCount" => "Passes upsell seen count",
        "projects" => "Per-project settings (allowedTools, etc.)",
        "promptQueueUseCount" => "Prompt queue usage count",
        "recommendedSubscription" => "Recommended subscription plan",
        "s1mAccessCache" => "S1M access cache",
        "shiftEnterKeyBindingInstalled" => "Shift+Enter keybinding installed",
        "showExpandedTodos" => "Show expanded todo list",
        "showSpinnerTree" => "Show spinner tree UI",
        "skillUsage" => "Skill usage statistics",
        "sonnet45MigrationComplete" => "Sonnet 4.5 migration done",
        "statsigModel" => "Statsig model config",
        "subscriptionNoticeCount" => "Subscription notice count",
        "subscriptionUpsellShownCount" => "Subscription upsell shown count",
        "thinkingMigrationComplete" => "Thinking mode migration done",
        "tipsHistory" => "Tip display history (startup counts)",
        "userID" => "Anonymous user identifier",
        _ => return None,
    })
}

fn print_value_detail(v: &serde_json::Value) {
    match v {
        serde_json::Value::Object(map) => {
            let max_key_len = map.keys().map(|k| k.len()).max().unwrap_or(0);
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for k in keys {
                let val = &map[k];
                let type_label = value_type_label(val);
                let preview = value_preview(val);
                println!(
                    "  {:<width$}  {:<8} {}",
                    k.cyan(),
                    type_label.dimmed(),
                    preview,
                    width = max_key_len
                );
            }
        }
        serde_json::Value::Array(arr) => {
            let show = 5;
            for (i, item) in arr.iter().enumerate().take(show) {
                let s = serde_json::to_string(item).unwrap_or_default();
                if s.len() > 100 {
                    println!("  [{}] {}...", i, &s[..97]);
                } else {
                    println!("  [{}] {}", i, s);
                }
            }
            if arr.len() > show {
                println!("  ... ({} more)", arr.len() - show);
            }
        }
        _ => {
            println!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
        }
    }
}

fn config_command(key: Option<String>, raw: bool) {
    let home = match dirs::home_dir() {
        Some(h) => h,
        None => {
            eprintln!("{}", "Error: Could not find home directory".red());
            std::process::exit(1);
        }
    };

    let claude_json = home.join(".claude.json");
    let content = match fs::read_to_string(&claude_json) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{}: {}", "Error reading ~/.claude.json".red(), e);
            std::process::exit(1);
        }
    };

    let value: serde_json::Value = match serde_json::from_str(&content) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("{}: {}", "Error parsing ~/.claude.json".red(), e);
            std::process::exit(1);
        }
    };

    if raw {
        println!(
            "{}",
            serde_json::to_string_pretty(&value).unwrap_or_default()
        );
        return;
    }

    match key {
        Some(k) => {
            // Lookup the key (supports dot-separated paths)
            let mut current = &value;
            for part in k.split('.') {
                current = match current.get(part) {
                    Some(v) => v,
                    None => {
                        eprintln!("{}: key \"{}\" not found", "Error".red(), k);
                        std::process::exit(1);
                    }
                };
            }
            println!("{} {}", "~/.claude.json".dimmed(), k.bold());
            println!();
            print_value_detail(current);
        }
        None => {
            println!("{}", "~/.claude.json".bold());
            println!();
            if let serde_json::Value::Object(map) = &value {
                let max_key_len = map.keys().map(|k| k.len()).max().unwrap_or(0);
                let mut keys: Vec<&String> = map.keys().collect();
                keys.sort();
                for k in keys {
                    let v = &map[k];
                    let type_label = value_type_label(v);
                    let preview = value_preview(v);
                    let desc = claude_json_key_description(k)
                        .map(|d| format!("  # {}", d).dimmed().to_string())
                        .unwrap_or_default();
                    println!(
                        "  {:<width$}  {:<8} {}{}",
                        k.cyan(),
                        type_label.dimmed(),
                        preview,
                        desc,
                        width = max_key_len
                    );
                }
            }
        }
    }
}

struct RiskyPattern {
    pattern: &'static str,
    reason: &'static str,
}

const RISKY_PATTERNS: &[RiskyPattern] = &[
    // Arbitrary code execution
    RiskyPattern {
        pattern: "Bash(python:",
        reason: "arbitrary code execution via python",
    },
    RiskyPattern {
        pattern: "Bash(python3:",
        reason: "arbitrary code execution via python3",
    },
    RiskyPattern {
        pattern: "Bash(node:",
        reason: "arbitrary code execution via node",
    },
    RiskyPattern {
        pattern: "Bash(source:",
        reason: "arbitrary script sourcing",
    },
    // File destruction
    RiskyPattern {
        pattern: "Bash(rm:",
        reason: "file deletion",
    },
    // Destructive git operations
    RiskyPattern {
        pattern: "Bash(git push:",
        reason: "can force push and destroy remote history",
    },
    RiskyPattern {
        pattern: "Bash(git reset:",
        reason: "can discard uncommitted changes with --hard",
    },
    RiskyPattern {
        pattern: "Bash(git checkout:",
        reason: "can discard working tree changes",
    },
    // Overly broad wildcards
    RiskyPattern {
        pattern: "Bash(gh:*)",
        reason: "allows ALL gh commands including destructive ones",
    },
    RiskyPattern {
        pattern: "Bash(terraform:*)",
        reason: "allows ALL terraform commands including apply/destroy",
    },
    RiskyPattern {
        pattern: "Bash(pnpm:*)",
        reason: "allows ALL pnpm commands including pnpm exec",
    },
    RiskyPattern {
        pattern: "Bash(cat:",
        reason: "can bypass Read deny rules to read sensitive files",
    },
    // Infrastructure access
    RiskyPattern {
        pattern: "Bash(aws ",
        reason: "AWS CLI access (check scope)",
    },
    RiskyPattern {
        pattern: "Bash(AWS_PROFILE=",
        reason: "AWS CLI access with profile (check scope)",
    },
    // macOS
    RiskyPattern {
        pattern: "Bash(osascript",
        reason: "AppleScript can perform arbitrary macOS actions",
    },
    // Slack send
    RiskyPattern {
        pattern: "slack_send_message",
        reason: "can send Slack messages",
    },
];

fn check_risky(entry: &str) -> Option<&'static str> {
    RISKY_PATTERNS
        .iter()
        .find(|r| entry.starts_with(r.pattern) || entry.contains(r.pattern))
        .map(|r| r.reason)
}

fn print_permissions(
    label: &str,
    path: &std::path::Path,
    filter: Option<&str>,
    audit: bool,
    separator: bool,
) -> bool {
    let content = match fs::read_to_string(path) {
        Ok(c) => c,
        Err(_) => return false,
    };

    let value: serde_json::Value = match serde_json::from_str(&content) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("{}: {} ({})", "Error parsing".red(), label, e);
            return false;
        }
    };

    let permissions = match value.get("permissions") {
        Some(p) => p,
        None => return false,
    };

    let allow = permissions.get("allow").and_then(|v| v.as_array());
    let deny = permissions.get("deny").and_then(|v| v.as_array());

    if allow.is_none() && deny.is_none() {
        return false;
    }

    let matches_filter = |s: &str| -> bool {
        match filter {
            Some(f) => s.contains(f),
            None => true,
        }
    };

    let filtered_allow: Vec<&str> = allow
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str())
        .filter(|s| matches_filter(s))
        .collect();
    let filtered_deny: Vec<&str> = deny
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str())
        .filter(|s| matches_filter(s))
        .collect();

    if audit {
        // Audit mode: only show risky allow entries
        let risky: Vec<(&str, &str)> = filtered_allow
            .iter()
            .filter_map(|s| check_risky(s).map(|reason| (*s, reason)))
            .collect();

        if risky.is_empty() {
            return false;
        }

        if separator {
            println!();
        }
        println!("{}:", label.cyan());

        let max_len = risky.iter().map(|(s, _)| s.len()).max().unwrap_or(0);
        for (entry, reason) in &risky {
            println!(
                "    {:<width$}  -- {}",
                entry,
                reason.yellow(),
                width = max_len
            );
        }

        return true;
    }

    if filtered_allow.is_empty() && filtered_deny.is_empty() {
        return false;
    }

    if separator {
        println!();
    }
    println!("{}:", label.cyan());

    if !filtered_allow.is_empty() {
        println!("  {}:", "allow".green());
        for s in &filtered_allow {
            println!("    {}", s);
        }
    }

    if !filtered_deny.is_empty() {
        println!("  {}:", "deny".red());
        for s in &filtered_deny {
            println!("    {}", s);
        }
    }

    true
}

fn collect_settings_files(home: &std::path::Path) -> Vec<(String, std::path::PathBuf)> {
    let mut files = vec![(
        "~/.claude/settings.json".to_string(),
        home.join(".claude").join("settings.json"),
    )];

    if let Ok(config) = load_claude_config()
        && let Some(projects) = config.projects
    {
        let mut paths: Vec<&String> = projects.keys().collect();
        paths.sort();

        for project_path in paths {
            let base = Path::new(project_path);
            for filename in &["settings.json", "settings.local.json"] {
                let settings_path = base.join(".claude").join(filename);
                if settings_path.exists() {
                    let label = shorten_path(&settings_path.to_string_lossy());
                    files.push((label, settings_path));
                }
            }
        }
    }

    files
}

fn find_risky_entries(path: &std::path::Path) -> Vec<String> {
    let content = match fs::read_to_string(path) {
        Ok(c) => c,
        Err(_) => return vec![],
    };

    let value: serde_json::Value = match serde_json::from_str(&content) {
        Ok(v) => v,
        Err(_) => return vec![],
    };

    let allow = value
        .get("permissions")
        .and_then(|p| p.get("allow"))
        .and_then(|v| v.as_array());

    match allow {
        Some(items) => items
            .iter()
            .filter_map(|v| v.as_str())
            .filter(|s| check_risky(s).is_some())
            .map(|s| s.to_string())
            .collect(),
        None => vec![],
    }
}

fn remove_allow_entries(
    path: &std::path::Path,
    entries_to_remove: &[String],
) -> Result<(), String> {
    let content =
        fs::read_to_string(path).map_err(|e| format!("Error reading {}: {}", path.display(), e))?;

    let mut value: serde_json::Value = serde_json::from_str(&content)
        .map_err(|e| format!("Error parsing {}: {}", path.display(), e))?;

    let allow = value
        .get_mut("permissions")
        .and_then(|p| p.get_mut("allow"))
        .and_then(|v| v.as_array_mut());

    if let Some(arr) = allow {
        arr.retain(|v| {
            v.as_str()
                .map(|s| !entries_to_remove.contains(&s.to_string()))
                .unwrap_or(true)
        });
    }

    let pretty = serde_json::to_string_pretty(&value)
        .map_err(|e| format!("Error serializing JSON: {}", e))?;

    fs::write(path, format!("{}\n", pretty))
        .map_err(|e| format!("Error writing {}: {}", path.display(), e))?;

    Ok(())
}

fn permissions_command(filter: Option<String>, audit: bool, clean: bool, execute: bool) {
    let home = match dirs::home_dir() {
        Some(h) => h,
        None => {
            eprintln!("{}", "Error: Could not find home directory".red());
            std::process::exit(1);
        }
    };

    if clean && !audit {
        eprintln!("{}", "--clean requires --audit".red());
        std::process::exit(1);
    }

    if execute && !clean {
        eprintln!("{}", "--execute requires --clean".red());
        std::process::exit(1);
    }

    let files = collect_settings_files(&home);
    let filter_ref = filter.as_deref();

    if clean {
        // Clean mode: collect risky entries per file, then remove them
        let mut targets: Vec<(String, std::path::PathBuf, Vec<String>)> = Vec::new();

        for (label, path) in &files {
            let mut risky = find_risky_entries(path);
            if let Some(f) = filter_ref {
                risky.retain(|s| s.contains(f));
            }
            if !risky.is_empty() {
                targets.push((label.clone(), path.clone(), risky));
            }
        }

        if targets.is_empty() {
            println!("{}", "No risky patterns found. Nothing to clean.".green());
            return;
        }

        let total: usize = targets.iter().map(|(_, _, entries)| entries.len()).sum();
        println!(
            "Found {} risky entries across {} files:\n",
            total.to_string().yellow(),
            targets.len().to_string().yellow(),
        );

        for (label, _, entries) in &targets {
            println!("{}:", label.cyan());
            for entry in entries {
                let reason = check_risky(entry).unwrap_or("");
                println!("    {}  -- {}", entry.red(), reason.yellow());
            }
            println!();
        }

        if !execute {
            println!(
                "Run with {} {} {} to remove these entries.",
                "--audit".cyan(),
                "--clean".cyan(),
                "--execute".cyan(),
            );
            return;
        }

        // Execute removal
        let mut removed_total = 0;
        for (label, path, entries) in &targets {
            match remove_allow_entries(path, entries) {
                Ok(()) => {
                    println!(
                        "{} {} entries from {}",
                        "Removed".green(),
                        entries.len().to_string().yellow(),
                        label.cyan(),
                    );
                    removed_total += entries.len();
                }
                Err(e) => {
                    eprintln!("{}", e.red());
                }
            }
        }

        println!(
            "\n{} {} risky entries removed.",
            "Done.".green(),
            removed_total.to_string().yellow(),
        );
        return;
    }

    // Normal / audit display mode
    let mut found_any = false;

    for (label, path) in &files {
        if print_permissions(label, path, filter_ref, audit, found_any) {
            found_any = true;
        }
    }

    if !found_any {
        println!("{}", "No permissions found in any settings file.".yellow());
    }
}

fn status_command() {
    let home = match dirs::home_dir() {
        Some(h) => h,
        None => {
            eprintln!("{}", "Error: Could not find home directory".red());
            std::process::exit(1);
        }
    };

    let data_dir = dirs::data_local_dir()
        .unwrap_or_else(|| home.join(".local/share"))
        .join("cckit");

    println!("{}", "cckit Status".bold());
    println!();

    // Claude Code config files
    println!("{}", "Claude Code Files:".cyan());
    let claude_json = home.join(".claude.json");
    println!(
        "  ~/.claude.json              {}",
        get_file_info(&claude_json)
    );

    let settings_json = home.join(".claude").join("settings.json");
    println!(
        "  ~/.claude/settings.json     {}",
        get_file_info(&settings_json)
    );

    println!();

    // cckit data files
    println!("{}", "cckit Data Files:".cyan());
    let sessions_json = data_dir.join("sessions.json");
    println!(
        "  sessions.json               {}",
        get_file_info(&sessions_json)
    );
    if cfg!(target_os = "macos") {
        println!("    Path: ~/Library/Application Support/cckit/sessions.json");
    } else {
        println!("    Path: {}", sessions_json.display());
    }

    println!();

    // cckit config files
    println!("{}", "cckit Config Files:".cyan());
    let cwd_config = std::env::current_dir().ok().map(|p| p.join("config.toml"));
    let global_config = dirs::config_dir().map(|p| p.join("cckit/config.toml"));

    if let Some(ref path) = cwd_config {
        println!("  ./config.toml               {}", get_file_info(path));
    }
    if let Some(ref path) = global_config {
        let display_path = if cfg!(target_os = "macos") {
            "~/.config/cckit/config.toml".to_string()
        } else {
            shorten_path(&path.to_string_lossy())
        };
        println!("  {:<28}  {}", display_path, get_file_info(path));
    }

    println!();

    // Environment variables
    println!("{}", "Environment Variables:".cyan());
    println!(
        "  {:<24} {}",
        "HOME",
        std::env::var("HOME").unwrap_or_default().green()
    );

    println!();

    // Session summary
    if sessions_json.exists()
        && let Ok(content) = fs::read_to_string(&sessions_json)
        && let Ok(store) = serde_json::from_str::<serde_json::Value>(&content)
        && let Some(sessions) = store.get("sessions").and_then(|s| s.as_object())
    {
        let total = sessions.len();
        let active = sessions
            .values()
            .filter(|s| s.get("status").and_then(|v| v.as_str()) != Some("stopped"))
            .count();
        println!("{}", "Session Summary:".cyan());
        println!("  Total sessions: {}", total);
        println!("  Active: {}", active);
    }
}

/// Check hooks and print a warning if not installed.
/// Returns true if core hooks are missing (should block startup).
/// Extended hooks only produce a warning.
fn warn_if_hooks_missing() -> bool {
    let (missing_core, missing_extended) = monitor::setup::check_hooks_installed();

    if !missing_extended.is_empty() {
        eprintln!(
            "{}: optional hooks not configured ({}). Run {} to add them.",
            "Note".dimmed(),
            missing_extended.join(", "),
            "cckit session install".cyan()
        );
    }

    if missing_core.is_empty() {
        return false;
    }
    eprintln!(
        "{}: cckit core hooks are not configured (missing: {})",
        "Warning".yellow(),
        missing_core.join(", ")
    );
    eprintln!(
        "Run {} to install hooks, then restart Claude Code sessions.",
        "cckit session install".cyan()
    );
    eprintln!();
    true
}

/// Run the macOS session window app (`cckit app`, and `cckit session` with no subcommand).
#[cfg(target_os = "macos")]
fn run_window_app() {
    if warn_if_hooks_missing() {
        std::process::exit(1);
    }
    if let Err(e) = monitor::window::run_app() {
        eprintln!("{}: {}", "Error running app".red(), e);
        std::process::exit(1);
    }
}

fn tidy_up_command(skills_only: bool, mcp_only: bool, budget_only: bool) {
    let home = dirs::home_dir().expect("Could not find home directory");
    let global_claude = home.join(".claude");

    let run_skills = !mcp_only && !budget_only;
    let run_mcp = !skills_only && !budget_only;
    let run_budget = !skills_only && !mcp_only || budget_only;

    let mut warning_count = 0;
    let mut info_count = 0;

    println!("{}", "cckit tidy-up".bold());
    println!();

    // --- Skills checks ---
    if run_skills {
        println!("{}", "Skills".bold().underline());
        println!();

        // Check 1: Duplicate skills across projects
        {
            let mut by_name: std::collections::HashMap<String, Vec<String>> =
                std::collections::HashMap::new();

            // Global skills
            if let Ok(dirs) = fs::read_dir(global_claude.join("skills")) {
                for entry in dirs.flatten() {
                    let path = entry.path();
                    let is_dir = if path.is_symlink() {
                        fs::metadata(&path).is_ok_and(|m| m.is_dir())
                    } else {
                        path.is_dir()
                    };
                    if is_dir && path.join("SKILL.md").exists() {
                        let name = if let Ok(content) = fs::read_to_string(path.join("SKILL.md")) {
                            parse_frontmatter(&content).0.unwrap_or_else(|| {
                                path.file_name()
                                    .unwrap_or_default()
                                    .to_string_lossy()
                                    .to_string()
                            })
                        } else {
                            path.file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .to_string()
                        };
                        by_name.entry(name).or_default().push("global".to_string());
                    }
                }
            }

            // Project skills
            if let Ok(config) = load_claude_config()
                && let Some(projects) = config.projects
            {
                for project_path in projects.keys() {
                    let claude_dir = Path::new(project_path).join(".claude");
                    if claude_dir.join("skills").exists() {
                        for skill_source in scan_skills_with_paths(&claude_dir) {
                            by_name
                                .entry(skill_source.info.name)
                                .or_default()
                                .push(shorten_path(project_path));
                        }
                    }
                }
            }

            let dupes: Vec<_> = by_name.iter().filter(|(_, locs)| locs.len() > 1).collect();
            if dupes.is_empty() {
                println!("  {} No duplicate skills", "✓".green());
            } else {
                for (name, locations) in &dupes {
                    let has_global = locations.iter().any(|l| l == "global");
                    println!(
                        "  {} Skill {} found in {} locations",
                        "!".yellow(),
                        name.bright_cyan(),
                        locations.len()
                    );
                    for loc in locations.iter() {
                        println!("    {} {}", "↳".dimmed(), loc.dimmed());
                    }
                    if has_global {
                        println!(
                            "    {} Remove project copies (already in global)",
                            "→".dimmed()
                        );
                    } else {
                        println!(
                            "    {} {}",
                            "→".dimmed(),
                            format!("cckit skill promote --name {}", name).cyan()
                        );
                    }
                    warning_count += 1;
                }
            }
            println!();
        }

        // Check 2: Non-existent project paths
        {
            let mut stale_projects = Vec::new();
            if let Ok(config) = load_claude_config()
                && let Some(projects) = config.projects
            {
                for project_path in projects.keys() {
                    if !Path::new(project_path).exists() {
                        stale_projects.push(shorten_path(project_path));
                    }
                }
            }
            if stale_projects.is_empty() {
                println!("  {} No stale project paths", "✓".green());
            } else {
                println!(
                    "  {} {} non-existent project paths in ~/.claude.json",
                    "!".yellow(),
                    stale_projects.len()
                );
                for p in stale_projects.iter().take(5) {
                    println!("    {} {}", "↳".dimmed(), p.dimmed());
                }
                if stale_projects.len() > 5 {
                    println!(
                        "    {} ... and {} more",
                        "↳".dimmed(),
                        stale_projects.len() - 5
                    );
                }
                println!("    {} {}", "→".dimmed(), "cckit prune --execute".cyan());
                warning_count += 1;
            }
            println!();
        }

        // Check 3: Global skills count & token estimate
        {
            let mut total_tokens = 0usize;
            let mut skill_tokens: Vec<(String, usize)> = Vec::new();
            if let Ok(dirs) = fs::read_dir(global_claude.join("skills")) {
                for entry in dirs.flatten() {
                    let path = entry.path();
                    let is_dir = if path.is_symlink() {
                        fs::metadata(&path).is_ok_and(|m| m.is_dir())
                    } else {
                        path.is_dir()
                    };
                    if !is_dir {
                        continue;
                    }
                    let skill_file = path.join("SKILL.md");
                    if let Ok(content) = fs::read_to_string(&skill_file) {
                        let tokens = content.len() / 4;
                        let name = parse_frontmatter(&content).0.unwrap_or_else(|| {
                            path.file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .to_string()
                        });
                        total_tokens += tokens;
                        skill_tokens.push((name, tokens));
                    }
                }
            }
            skill_tokens.sort_by_key(|t| std::cmp::Reverse(t.1));
            let count = skill_tokens.len();
            if count > 15 || total_tokens > 5000 {
                println!(
                    "  {} {} global skills (~{} tokens estimated)",
                    "!".yellow(),
                    count,
                    format_token_count(total_tokens),
                );
                println!("    Largest:");
                for (name, tokens) in skill_tokens.iter().take(5) {
                    println!("      {} (~{})", name.dimmed(), format_token_count(*tokens));
                }
                println!(
                    "    {} Consider removing unused skills to save context budget",
                    "→".dimmed()
                );
                warning_count += 1;
            } else {
                println!(
                    "  {} {} global skills (~{} tokens)",
                    "✓".green(),
                    count,
                    format_token_count(total_tokens)
                );
            }
            println!();
        }

        // Check 4: Unused plugins (plugins with 0 skills and 0 agents)
        {
            let plugins = scan_plugins(&global_claude);
            let empty_plugins: Vec<_> = plugins
                .iter()
                .filter(|p| p.skills.is_empty() && p.agents.is_empty())
                .collect();
            if empty_plugins.is_empty() {
                println!(
                    "  {} All {} plugins provide skills or agents",
                    "✓".green(),
                    plugins.len()
                );
            } else {
                for plugin in &empty_plugins {
                    println!(
                        "  {} Plugin {} has no skills or agents",
                        "ℹ".blue(),
                        plugin.name.bright_cyan(),
                    );
                    println!(
                        "    {} {}",
                        "→".dimmed(),
                        format!("claude plugin uninstall {}", plugin.name).cyan()
                    );
                    info_count += 1;
                }
            }
            println!();
        }
    }

    // --- MCP checks ---
    if run_mcp {
        println!("{}", "MCP Servers".bold().underline());
        println!();

        // Check 5: Duplicate MCP servers across projects
        {
            let mut by_name: std::collections::HashMap<String, Vec<String>> =
                std::collections::HashMap::new();
            if let Ok(config) = load_claude_config()
                && let Some(projects) = config.projects
            {
                for project_path in projects.keys() {
                    let project_dir = Path::new(project_path);
                    if !project_dir.exists() {
                        continue;
                    }
                    for server in scan_mcp_servers(project_dir) {
                        by_name
                            .entry(server.name)
                            .or_default()
                            .push(shorten_path(project_path));
                    }
                }
            }

            let mcp_dupes_exclude = load_cckit_config().mcp_dupes_exclude;
            let dupes: Vec<_> = by_name
                .iter()
                .filter(|(name, locs)| {
                    locs.len() >= 3 && !is_mcp_dupe_excluded(name, &mcp_dupes_exclude)
                })
                .collect();
            if dupes.is_empty() {
                println!("  {} No widely duplicated MCP servers", "✓".green());
            } else {
                for (name, locations) in &dupes {
                    println!(
                        "  {} MCP server {} configured in {} projects",
                        "!".yellow(),
                        name.bright_cyan(),
                        locations.len()
                    );
                    for loc in locations.iter().take(5) {
                        println!("    {} {}", "↳".dimmed(), loc.dimmed());
                    }
                    if locations.len() > 5 {
                        println!("    {} ... and {} more", "↳".dimmed(), locations.len() - 5);
                    }
                    println!(
                        "    {} Consider moving to ~/.claude/.mcp.json for global access",
                        "→".dimmed()
                    );
                    warning_count += 1;
                }
            }
            println!();
        }

        // Check 6: MCP servers with missing binaries
        {
            let mut missing = Vec::new();
            if let Ok(config) = load_claude_config()
                && let Some(projects) = config.projects
            {
                for project_path in projects.keys() {
                    let project_dir = Path::new(project_path);
                    if !project_dir.exists() {
                        continue;
                    }
                    for server in scan_mcp_servers(project_dir) {
                        if server.server_type != "stdio" {
                            continue;
                        }
                        if let Some(ref cmd) = server.command {
                            let bin = cmd.split_whitespace().next().unwrap_or(cmd);
                            // Skip dynamic resolvers
                            if bin == "npx" || bin == "uvx" || bin == "bunx" {
                                continue;
                            }
                            let found = if bin.starts_with('/') || bin.starts_with('.') {
                                Path::new(bin).exists()
                            } else {
                                std::process::Command::new("which")
                                    .arg(bin)
                                    .output()
                                    .is_ok_and(|o| o.status.success())
                            };
                            if !found {
                                missing.push((
                                    server.name.clone(),
                                    bin.to_string(),
                                    shorten_path(project_path),
                                ));
                            }
                        }
                    }
                }
            }
            if missing.is_empty() {
                println!("  {} All MCP server binaries found", "✓".green());
            } else {
                for (name, bin, project) in &missing {
                    println!(
                        "  {} MCP server {} binary not found: {}",
                        "!".yellow(),
                        name.bright_cyan(),
                        bin.red()
                    );
                    println!("    {} in {}", "↳".dimmed(), project.dimmed());
                    warning_count += 1;
                }
            }
            println!();
        }
    }

    // --- Context budget ---
    if run_budget {
        println!("{}", "Context Budget".bold().underline());
        println!();

        let mut global_skill_tokens = 0usize;
        let mut global_skill_count = 0usize;
        if let Ok(dirs) = fs::read_dir(global_claude.join("skills")) {
            for entry in dirs.flatten() {
                let path = entry.path();
                let is_dir = if path.is_symlink() {
                    fs::metadata(&path).is_ok_and(|m| m.is_dir())
                } else {
                    path.is_dir()
                };
                if is_dir && let Ok(content) = fs::read_to_string(path.join("SKILL.md")) {
                    global_skill_tokens += content.len() / 4;
                    global_skill_count += 1;
                }
            }
        }

        // Plugin skills count (token estimation requires install_path, use rough estimate)
        let plugins = scan_plugins(&global_claude);
        let plugin_skill_count: usize = plugins.iter().map(|p| p.skills.len()).sum();
        // Rough estimate: ~200 tokens per plugin skill on average
        let plugin_tokens = plugin_skill_count * 200;

        // CLAUDE.md tokens
        let mut claude_md_tokens = 0usize;
        if let Ok(content) = fs::read_to_string(global_claude.join("CLAUDE.md")) {
            claude_md_tokens += content.len() / 4;
        }
        if let Ok(content) = fs::read_to_string("CLAUDE.md") {
            claude_md_tokens += content.len() / 4;
        }

        // Global agents tokens
        let mut agent_tokens = 0usize;
        let mut agent_count = 0usize;
        let agents_dir = global_claude.join("agents");
        if let Ok(dirs) = fs::read_dir(&agents_dir) {
            for entry in dirs.flatten() {
                let path = entry.path();
                if path.extension().is_some_and(|e| e == "md")
                    && let Ok(content) = fs::read_to_string(&path)
                {
                    agent_tokens += content.len() / 4;
                    agent_count += 1;
                }
            }
        }

        let total = global_skill_tokens + plugin_tokens + claude_md_tokens + agent_tokens;

        println!(
            "  Global skills:    ~{:>6} tokens ({} skills)",
            format_token_count(global_skill_tokens),
            global_skill_count,
        );
        println!(
            "  Plugin skills:    ~{:>6} tokens ({} skills from {} plugins)",
            format_token_count(plugin_tokens),
            plugin_skill_count,
            plugins.len(),
        );
        println!(
            "  Agents:           ~{:>6} tokens ({} agents)",
            format_token_count(agent_tokens),
            agent_count,
        );
        println!(
            "  CLAUDE.md files:  ~{:>6} tokens",
            format_token_count(claude_md_tokens),
        );
        println!("  {}", "─".repeat(40).dimmed());
        println!(
            "  Total:            ~{:>6} tokens",
            format_token_count(total),
        );
        println!();

        if total > 20000 {
            println!(
                "  {} High context usage. Consider removing unused skills/plugins.",
                "!".yellow()
            );
            warning_count += 1;
        } else {
            println!("  {} Context usage looks reasonable", "✓".green());
            info_count += 1;
        }
        println!();
    }

    // Summary
    println!(
        "{}: {} warnings, {} info",
        "Summary".bold(),
        if warning_count > 0 {
            warning_count.to_string().yellow().to_string()
        } else {
            "0".green().to_string()
        },
        info_count
    );
}

fn format_token_count(tokens: usize) -> String {
    if tokens >= 1000 {
        format!("{:.1}k", tokens as f64 / 1000.0)
    } else {
        format!("{}", tokens)
    }
}

fn doctor_command() {
    let home = match dirs::home_dir() {
        Some(h) => h,
        None => {
            eprintln!("{}", "Error: Could not find home directory".red());
            std::process::exit(1);
        }
    };

    println!("{}", "cckit Doctor".bold());
    println!();

    let mut issues: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    // Check ~/.claude.json
    print!("Checking ~/.claude.json ... ");
    let claude_json = home.join(".claude.json");
    if claude_json.exists() {
        println!("{}", "ok".green());
    } else {
        println!("{}", "not found".yellow());
        warnings.push("~/.claude.json not found (no projects registered yet)".to_string());
    }

    // Check ~/.claude/settings.json
    print!("Checking ~/.claude/settings.json ... ");
    let settings_json = home.join(".claude").join("settings.json");
    if !settings_json.exists() {
        println!("{}", "not found".red());
        issues.push("~/.claude/settings.json not found".to_string());
        issues.push("  Run: cckit session install".to_string());
    } else {
        println!("{}", "ok".green());

        // Check hooks configuration
        let (missing_core, missing_extended) = monitor::setup::check_hooks_installed();
        for event in monitor::setup::hook_events() {
            print!("Checking {} hook ... ", event);
            if missing_core.contains(event) {
                println!("{}", "not configured".red());
            } else if missing_extended.contains(event) {
                println!("{}", "not configured (optional)".yellow());
            } else {
                println!("{}", "ok".green());
            }
        }
        if !missing_core.is_empty() {
            issues.push(format!("Missing core hooks: {}", missing_core.join(", ")));
            issues.push("  Run: cckit session install".to_string());
        }
        if !missing_extended.is_empty() {
            warnings.push(format!(
                "Missing optional hooks: {}",
                missing_extended.join(", ")
            ));
            warnings.push("  Run: cckit session install".to_string());
        }
    }

    // Check data directory
    print!("Checking data directory ... ");
    let data_dir = dirs::data_local_dir()
        .unwrap_or_else(|| home.join(".local/share"))
        .join("cckit");
    if data_dir.exists() {
        println!("{}", "ok".green());
    } else {
        println!("{} (will be created on first use)", "not found".yellow());
        warnings.push(format!(
            "Data directory not found: {} (will be created on first use)",
            data_dir.display()
        ));
    }

    println!();

    // Print summary
    if issues.is_empty() && warnings.is_empty() {
        println!("{} All checks passed!", "✓".green());
    } else {
        if !issues.is_empty() {
            println!("{}", "Issues:".red().bold());
            for issue in &issues {
                println!("  {} {}", "✗".red(), issue);
            }
            println!();
        }

        if !warnings.is_empty() {
            println!("{}", "Warnings:".yellow().bold());
            for warning in &warnings {
                println!("  {} {}", "!".yellow(), warning);
            }
            println!();
        }

        if !issues.is_empty() {
            std::process::exit(1);
        }
    }
}

fn prune_command(execute: bool, no_backup: bool) {
    let home = match dirs::home_dir() {
        Some(h) => h,
        None => {
            eprintln!("{}", "Error: Could not find home directory".red());
            std::process::exit(1);
        }
    };

    let config_path = home.join(".claude.json");

    // Read the config file as raw JSON to preserve structure
    let content = match fs::read_to_string(&config_path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{}: {}", "Error reading ~/.claude.json".red(), e);
            std::process::exit(1);
        }
    };

    let mut json: serde_json::Value = match serde_json::from_str(&content) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("{}: {}", "Error parsing ~/.claude.json".red(), e);
            std::process::exit(1);
        }
    };

    // Get projects section
    let projects = match json.get("projects").and_then(|v| v.as_object()) {
        Some(p) => p,
        None => {
            println!("No projects found in ~/.claude.json");
            return;
        }
    };

    // Find non-existent paths
    let non_existent: Vec<String> = projects
        .keys()
        .filter(|path| !Path::new(path).exists())
        .cloned()
        .collect();

    if non_existent.is_empty() {
        println!("{}", "All project paths exist. Nothing to prune.".green());
        return;
    }

    // Display non-existent paths
    println!(
        "Found {} non-existent paths in ~/.claude.json:",
        non_existent.len().to_string().yellow()
    );
    for path in &non_existent {
        println!("  {} {}", "-".dimmed(), path.red());
    }

    if !execute {
        println!();
        println!("Run with {} to remove these paths.", "--execute".cyan());
        return;
    }

    // Create backup unless --no-backup is specified
    if !no_backup {
        let backup_path = home.join(".claude.json.bak");
        if let Err(e) = fs::copy(&config_path, &backup_path) {
            eprintln!("{}: {}", "Error creating backup".red(), e);
            std::process::exit(1);
        }
        println!();
        println!(
            "{} {}",
            "Backup created:".green(),
            backup_path.display().to_string().dimmed()
        );
    }

    // Remove non-existent paths from JSON
    if let Some(projects_obj) = json.get_mut("projects").and_then(|v| v.as_object_mut()) {
        for path in &non_existent {
            projects_obj.remove(path);
        }
    }

    // Write back to file
    let pretty = match serde_json::to_string_pretty(&json) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{}: {}", "Error serializing JSON".red(), e);
            std::process::exit(1);
        }
    };

    if let Err(e) = fs::write(&config_path, pretty) {
        eprintln!("{}: {}", "Error writing ~/.claude.json".red(), e);
        std::process::exit(1);
    }

    println!(
        "{} {} non-existent paths from ~/.claude.json",
        "Removed".green(),
        non_existent.len().to_string().yellow()
    );
}

struct LsOptions {
    all: bool,
    path_filter: Option<String>,
    duplicates: bool,
    no_skills: bool,
    no_agents: bool,
    no_mcp: bool,
    no_commands: bool,
    mcp_filter: Option<String>,
    skill_filter: Option<String>,
}

fn ls_command(opts: LsOptions) {
    let config = match load_claude_config() {
        Ok(config) => config,
        Err(e) => {
            eprintln!("{}: {}", "Error loading ~/.claude.json".red(), e);
            std::process::exit(1);
        }
    };

    let cckit_config = load_cckit_config();

    let projects = match config.projects {
        Some(projects) => projects,
        None => {
            println!("No projects found in ~/.claude.json");
            return;
        }
    };

    // Get global ~/.claude info
    let global_info = get_global_info();

    // Get home directory path for deduplication
    let home_path = dirs::home_dir()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();

    // Collect projects and track seen git remotes for deduplication
    // Maps remote URL to the path of the first project with that remote
    let mut seen_remotes: HashMap<String, String> = HashMap::new();
    let mut project_infos: Vec<ProjectInfo> = Vec::new();
    let mut duplicates: Vec<(String, String)> = Vec::new(); // (skipped_path, kept_path)

    let filtered_paths: Vec<&String> = projects
        .keys()
        .filter(|path| {
            // Skip home directory (already shown as global)
            if *path == &home_path {
                return false;
            }
            // Skip disabled paths from config.toml
            if is_path_disabled(path, &cckit_config.disable_paths) {
                return false;
            }
            if let Some(ref filter) = opts.path_filter {
                path.contains(filter)
            } else {
                true
            }
        })
        .collect();

    // Build project infos first, then deduplicate
    let mut all_infos: Vec<(ProjectInfo, Option<String>)> = filtered_paths
        .iter()
        .map(|path| {
            let info = get_project_info(path);
            let remote = get_git_remote_url(path);
            (info, remote)
        })
        .collect();

    // Sort: projects with skills/agents/commands first, then mcp, then by path length
    all_infos.sort_by(|a, b| {
        // Priority: skills/agents/commands > mcp only > nothing
        fn priority(info: &ProjectInfo) -> u8 {
            if !info.skills.is_empty() || !info.agents.is_empty() || !info.commands.is_empty() {
                0 // highest priority
            } else if !info.mcp_servers.is_empty() {
                1
            } else {
                2 // lowest priority
            }
        }
        let a_priority = priority(&a.0);
        let b_priority = priority(&b.0);
        match a_priority.cmp(&b_priority) {
            std::cmp::Ordering::Equal => a.0.path.len().cmp(&b.0.path.len()),
            other => other,
        }
    });

    // Filter by MCP server name if specified
    let all_infos: Vec<(ProjectInfo, Option<String>)> =
        if let Some(ref mcp_filter) = opts.mcp_filter {
            all_infos
                .into_iter()
                .filter(|(info, _)| {
                    info.mcp_servers
                        .iter()
                        .any(|server| server.name.contains(mcp_filter.as_str()))
                })
                .collect()
        } else {
            all_infos
        };

    // Filter by skill name if specified
    let all_infos: Vec<(ProjectInfo, Option<String>)> =
        if let Some(ref skill_filter) = opts.skill_filter {
            all_infos
                .into_iter()
                .filter(|(info, _)| {
                    info.skills
                        .iter()
                        .any(|skill| skill.name.contains(skill_filter.as_str()))
                })
                .collect()
        } else {
            all_infos
        };

    // Deduplicate by git remote
    for (info, remote) in all_infos {
        if let Some(ref url) = remote {
            if let Some(kept_path) = seen_remotes.get(url) {
                duplicates.push((info.path.clone(), kept_path.clone()));
                continue;
            }
            seen_remotes.insert(url.clone(), info.path.clone());
        }
        project_infos.push(info);
    }

    project_infos.sort_by(|a, b| a.path.cmp(&b.path));

    // Check if project has visible content based on options
    let has_visible_content = |p: &ProjectInfo| {
        (!opts.no_skills && !p.skills.is_empty())
            || (!opts.no_agents && !p.agents.is_empty())
            || (!opts.no_commands && !p.commands.is_empty())
            || (!opts.no_mcp && !p.mcp_servers.is_empty())
            || !p.plugins.is_empty() // plugins always shown if present
    };

    // Check if global matches filter criteria
    let global_matches_filters = {
        let mcp_ok = opts.mcp_filter.as_ref().is_none_or(|filter| {
            global_info
                .mcp_servers
                .iter()
                .any(|s| s.name.contains(filter.as_str()))
        });
        let skill_ok = opts.skill_filter.as_ref().is_none_or(|filter| {
            global_info
                .skills
                .iter()
                .any(|s| s.name.contains(filter.as_str()))
        });
        mcp_ok && skill_ok
    };

    let has_global_content = has_visible_content(&global_info) && global_matches_filters;

    let display_infos: Vec<&ProjectInfo> = if opts.all {
        project_infos.iter().collect()
    } else {
        project_infos
            .iter()
            .filter(|p| has_visible_content(p))
            .collect()
    };

    let total_with_content = display_infos.len() + if has_global_content { 1 } else { 0 };

    if !has_global_content && display_infos.is_empty() {
        println!("No projects with visible content found.");
        println!("Use {} to show all projects.", "--all".cyan());
        return;
    }

    println!(
        "{} projects ({} with content)\n",
        (projects.len() + 1).to_string().cyan(),
        total_with_content.to_string().green()
    );

    // Print global first
    if has_global_content || opts.all {
        print_project(&global_info, &opts);
    }

    // Print project infos
    for info in display_infos {
        print_project(info, &opts);
    }

    // Print duplicates
    if opts.duplicates && !duplicates.is_empty() {
        duplicates.sort_by(|a, b| a.0.cmp(&b.0));
        println!("{}", "Duplicates (same git remote):".dimmed());
        for (skipped, kept) in &duplicates {
            println!("  {} {} {}", skipped.dimmed(), "->".dimmed(), kept.dimmed());
        }
    }
}

fn parse_hook_notification(
    hook_json: &serde_json::Value,
    default_title: &str,
    subtitle_override: &Option<String>,
) -> (String, Option<String>, String) {
    let cwd = hook_json.get("cwd").and_then(|v| v.as_str());

    // Extract project name from cwd
    let title = cwd
        .and_then(|cwd| std::path::Path::new(cwd).file_name())
        .and_then(|name| name.to_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| default_title.to_string());

    // Build subtitle: use override if provided, otherwise show shortened path
    let subtitle = if subtitle_override.is_some() {
        subtitle_override.clone()
    } else {
        cwd.map(|cwd| {
            // Shorten path: replace home dir with ~
            if let Some(home) = dirs::home_dir() {
                let home_str = home.to_string_lossy().to_string();
                if cwd.starts_with(&home_str) {
                    return cwd.replacen(&home_str, "~", 1);
                }
            }
            cwd.to_string()
        })
    };

    let event = hook_json
        .get("hook_event_name")
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown");

    // Build message based on event type
    let message = match event {
        "Stop" => build_stop_message(hook_json),
        "SessionStart" => "Session started".to_string(),
        "SessionEnd" => "Session ended".to_string(),
        _ => format!("Event: {}", event),
    };

    (title, subtitle, message)
}

fn build_stop_message(hook_json: &serde_json::Value) -> String {
    let mut lines = Vec::new();

    // Get session info from storage
    let session_id = hook_json.get("session_id").and_then(|v| v.as_str());
    if let Some(sid) = session_id {
        let storage = monitor::storage::Storage::new();
        let store = storage.load();

        if let Some(session) = store.sessions.values().find(|s| s.session_id == sid) {
            // Stats line: duration + prompts + tools
            let duration = chrono::Utc::now().signed_duration_since(session.created_at);
            let mut stats = vec![format_duration(duration)];
            if session.prompt_count > 0 {
                stats.push(format!("{}p", session.prompt_count));
            }
            if session.tool_count > 0 {
                stats.push(format!("{}t", session.tool_count));
            }
            lines.push(stats.join(" / "));

            // Last tool
            if let Some(ref tool) = session.last_tool {
                let tool_line = if let Some(ref input) = session.last_tool_input {
                    format!("{} > {}", tool, input)
                } else {
                    tool.clone()
                };
                lines.push(tool_line);
            }
        }
    }

    // Get last assistant message from transcript
    if let Some(transcript_path) = hook_json.get("transcript_path").and_then(|v| v.as_str())
        && let Some(msg) = get_last_assistant_message(transcript_path)
    {
        lines.push(msg);
    }

    if lines.is_empty() {
        "Done".to_string()
    } else {
        lines.join("\n")
    }
}

fn format_duration(duration: chrono::Duration) -> String {
    let secs = duration.num_seconds();
    if secs < 60 {
        format!("{}s", secs)
    } else if secs < 3600 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else {
        format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
    }
}

fn get_last_assistant_message(transcript_path: &str) -> Option<String> {
    let content = fs::read_to_string(transcript_path).ok()?;

    // Parse JSONL from the end and find last assistant message
    for line in content.lines().rev() {
        if line.trim().is_empty() {
            continue;
        }

        if let Ok(json) = serde_json::from_str::<serde_json::Value>(line)
            && json.get("type").and_then(|t| t.as_str()) == Some("assistant")
            && let Some(content_arr) = json
                .get("message")
                .and_then(|m| m.get("content"))
                .and_then(|c| c.as_array())
        {
            for item in content_arr {
                if item.get("type").and_then(|t| t.as_str()) == Some("text")
                    && let Some(text) = item.get("text").and_then(|t| t.as_str())
                {
                    // Take first 3 lines, truncate to 200 chars
                    let summary: String = text.lines().take(3).collect::<Vec<_>>().join("\n");
                    let chars: Vec<char> = summary.chars().collect();
                    if chars.len() > 200 {
                        return Some(format!("{}...", chars[..200].iter().collect::<String>()));
                    }
                    return Some(summary);
                }
            }
        }
    }

    None
}

pub fn run() {
    let cli = Cli::parse();

    match cli.command {
        Some(Commands::Ls {
            all,
            path_filter,
            duplicates,
            no_skills,
            no_agents,
            no_mcp,
            no_commands,
            mcp_filter,
            skill_filter,
        }) => {
            ls_command(LsOptions {
                all,
                path_filter,
                duplicates,
                no_skills,
                no_agents,
                no_mcp,
                no_commands,
                mcp_filter,
                skill_filter,
            });
        }
        Some(Commands::Prune { execute, no_backup }) => {
            prune_command(execute, no_backup);
        }
        Some(Commands::Config { key, raw }) => {
            config_command(key, raw);
        }
        Some(Commands::Skill { command }) => match command {
            SkillCommands::Ls {
                project_path,
                filter,
                scope,
                dupes,
            } => {
                skill_ls_command(project_path, filter, scope, dupes);
            }
            SkillCommands::Copy {
                filter,
                from,
                name,
                force,
            } => {
                skill_copy_command(filter, from, name, force);
            }
            SkillCommands::Promote {
                filter,
                name,
                force,
                dry_run,
            } => {
                skill_promote_command(filter, name, force, dry_run);
            }
            SkillCommands::Remove {
                filter,
                scope,
                execute,
            } => {
                skill_remove_command(filter, scope, execute);
            }
            SkillCommands::Validate { spec, verbose } => {
                skill_validate_command(spec.as_deref(), verbose);
            }
            SkillCommands::Stale {
                days,
                all,
                desc,
                json,
            } => {
                skill_stale_command(days, all, desc, json);
            }
        },
        Some(Commands::Mcp { command }) => match command {
            McpCommands::Ls {
                filter,
                scope,
                dupes,
            } => {
                mcp_ls_command(filter, scope, dupes);
            }
            McpCommands::Show { name, json, reveal } => {
                mcp_show_command(&name, json, reveal);
            }
            McpCommands::Remove {
                filter,
                scope,
                execute,
                no_backup,
            } => {
                mcp_remove_command(filter, scope, execute, no_backup);
            }
            McpCommands::Copy {
                filter,
                from,
                name,
                force,
            } => {
                mcp_copy_command(filter, from, name, force);
            }
            McpCommands::Prune { execute, no_backup } => {
                mcp_prune_command(execute, no_backup);
            }
        },
        Some(Commands::Agent { command }) => match command {
            AgentCommands::Ls {
                filter,
                scope,
                dupes,
            } => {
                agent_ls_command(filter, scope, dupes);
            }
            AgentCommands::HowToRemove { filter } => {
                agent_how_to_remove_command(filter);
            }
        },
        Some(Commands::Marketplace { command }) => match command {
            MarketplaceCommands::Summary { path } => {
                crate::marketplace::summary_command(Path::new(&path));
            }
            MarketplaceCommands::Doctor { path } => {
                crate::marketplace::doctor_command(Path::new(&path));
            }
        },
        Some(Commands::Status) => {
            status_command();
        }
        Some(Commands::Doctor) => {
            doctor_command();
        }
        Some(Commands::TidyUp {
            skills_only,
            mcp_only,
            budget_only,
        }) => {
            tidy_up_command(skills_only, mcp_only, budget_only);
        }
        Some(Commands::Permissions {
            filter,
            audit,
            clean,
            execute,
        }) => {
            permissions_command(filter, audit, clean, execute);
        }
        Some(Commands::Usage { json }) => {
            if let Err(e) = crate::usage::run_usage(json) {
                eprintln!("{}: {}", "Error reading usage".red(), e);
                std::process::exit(1);
            }
        }
        Some(Commands::Monitor { command }) => {
            // Bare `cckit monitor` is the listing, the only thing there is to do here.
            let MonitorCommands::Ls {
                days,
                filter,
                alive,
                include_missing,
                json,
            } = command.unwrap_or(MonitorCommands::Ls {
                days: 90,
                filter: None,
                alive: false,
                include_missing: false,
                json: false,
            });
            let opts = crate::history::monitor_usage::MonitorLsOpts {
                days,
                filter,
                alive,
                include_missing,
                json,
            };
            match crate::history::monitor_usage::run_monitor_ls(opts) {
                Ok(code) => std::process::exit(code),
                Err(e) => {
                    eprintln!("{}: {}", "Error listing monitors".red(), e);
                    std::process::exit(1);
                }
            }
        }
        Some(Commands::Session { command }) => {
            match command {
                Some(SessionCommands::Ls) => {
                    monitor::print_sessions_list();
                }
                Some(SessionCommands::Search {
                    terms,
                    limit,
                    json,
                    exact,
                }) => {
                    let opts = crate::history::SearchOpts {
                        terms,
                        limit,
                        json,
                        exact,
                    };
                    match crate::history::run_search(opts) {
                        Ok(code) => std::process::exit(code),
                        Err(e) => {
                            eprintln!("{}: {}", "Error running session search".red(), e);
                            std::process::exit(1);
                        }
                    }
                }
                Some(SessionCommands::Recent { days, limit, json }) => {
                    let opts = crate::history::recent::RecentOpts { days, limit, json };
                    match crate::history::recent::run_recent(opts) {
                        Ok(code) => std::process::exit(code),
                        Err(e) => {
                            eprintln!("{}: {}", "Error listing recent sessions".red(), e);
                            std::process::exit(1);
                        }
                    }
                }
                Some(SessionCommands::Bookmark { command }) => {
                    use crate::history::bookmark;
                    let result = match command {
                        BookmarkCommands::Set {
                            session_id,
                            name,
                            current,
                            tags,
                        } => {
                            // `set <NAME>` with a single argument reads as a name, not an id,
                            // when --current says which session is meant.
                            let (target, name) = match (current, session_id, name) {
                                (true, first, second) => {
                                    (bookmark::Target::Current, second.or(first))
                                }
                                (false, Some(id), name) => (bookmark::Target::Id(id), name),
                                (false, None, _) => {
                                    eprintln!(
                                        "error: give a session id (from `cckit session search`) or --current."
                                    );
                                    std::process::exit(2);
                                }
                            };
                            bookmark::run_set(target, name, tags)
                        }
                        BookmarkCommands::Update {
                            session_id,
                            name,
                            current,
                            tags,
                            cwd,
                        } => {
                            // Same reading as `set`: under --current a lone argument is
                            // the name. With no argument at all it is --current too:
                            // `update` only edits a bookmark that exists, so guessing the
                            // session cannot create one by mistake.
                            let (target, name) = match (current, session_id, name) {
                                (true, first, second) => {
                                    (bookmark::Target::Current, second.or(first))
                                }
                                (false, Some(id), name) => (bookmark::Target::Id(id), name),
                                (false, None, _) => (bookmark::Target::Current, None),
                            };
                            bookmark::run_update(target, name, tags, cwd)
                        }
                        BookmarkCommands::Ls {
                            tag,
                            here,
                            all,
                            group_by,
                            recent,
                            json,
                        } => bookmark::run_ls(
                            tag,
                            here,
                            all,
                            group_by.map(Into::into),
                            if recent {
                                bookmark::SortBy::Active
                            } else {
                                bookmark::SortBy::Bookmarked
                            },
                            json,
                        ),
                        BookmarkCommands::Id { query } => bookmark::run_id(&query),
                        BookmarkCommands::Tag {
                            session_id,
                            tags,
                            rm,
                        } => bookmark::run_tag(&session_id, tags, rm),
                        BookmarkCommands::Rm { session_id } => bookmark::run_rm(&session_id),
                        BookmarkCommands::Hide { session_id } => {
                            bookmark::run_hide(&session_id, true)
                        }
                        BookmarkCommands::Unhide { session_id } => {
                            bookmark::run_hide(&session_id, false)
                        }
                    };
                    match result {
                        Ok(code) => std::process::exit(code),
                        Err(e) => {
                            eprintln!("{}: {}", "Error bookmarking session".red(), e);
                            std::process::exit(1);
                        }
                    }
                }
                Some(SessionCommands::Hook { event }) => {
                    if let Err(e) = monitor::hook::handle_hook(event.as_deref()) {
                        monitor::hook::log_error("hook", &e.to_string());
                        std::process::exit(1);
                    }
                }
                Some(SessionCommands::Install { force, codex, agy }) => {
                    let result = if agy {
                        monitor::setup::run_install_agy(force)
                    } else if codex {
                        monitor::setup::run_install_codex(force)
                    } else {
                        monitor::setup::run_install(force)
                    };
                    if let Err(e) = result {
                        eprintln!("{}: {}", "Error installing hooks".red(), e);
                        std::process::exit(1);
                    }
                }
                Some(SessionCommands::Status) => {
                    if let Err(e) = monitor::setup::show_status() {
                        eprintln!("{}: {}", "Error showing status".red(), e);
                        std::process::exit(1);
                    }
                }
                Some(SessionCommands::Uninstall { codex, agy }) => {
                    let result = if agy {
                        monitor::setup::run_uninstall_agy()
                    } else if codex {
                        monitor::setup::run_uninstall_codex()
                    } else {
                        monitor::setup::run_uninstall()
                    };
                    if let Err(e) = result {
                        eprintln!("{}: {}", "Error uninstalling hooks".red(), e);
                        std::process::exit(1);
                    }
                }
                Some(SessionCommands::Sync { execute }) => {
                    run_sync(execute);
                }
                Some(SessionCommands::Snapshot) => {
                    if let Err(e) = monitor::snapshot::run_snapshot() {
                        eprintln!("{}: {}", "Error".red(), e);
                        std::process::exit(1);
                    }
                }
                Some(SessionCommands::Restore {
                    execute,
                    from,
                    interval,
                }) => {
                    if let Err(e) =
                        monitor::snapshot::run_restore(from.as_deref(), execute, interval)
                    {
                        eprintln!("{}: {}", "Error".red(), e);
                        std::process::exit(1);
                    }
                }
                Some(SessionCommands::Focus { project }) => {
                    match monitor::focus::focus_ghostty_tab(&project) {
                        Ok(true) => {
                            println!("{}", format!("Focused tab matching '{}'", project).green())
                        }
                        Ok(false) => {
                            eprintln!(
                                "{}",
                                format!("No tab found matching '{}'", project).yellow()
                            );
                            std::process::exit(1);
                        }
                        Err(e) => {
                            eprintln!("{}: {}", "Error focusing tab".red(), e);
                            std::process::exit(1);
                        }
                    }
                }
                #[cfg(target_os = "macos")]
                Some(SessionCommands::DumpUi) => match monitor::focus::ax::dump_ghostty_ui_tree() {
                    Ok(tree) => println!("{}", tree),
                    Err(e) => {
                        eprintln!("{}: {}", "Error dumping UI tree".red(), e);
                        std::process::exit(1);
                    }
                },
                #[cfg(not(target_os = "macos"))]
                Some(SessionCommands::DumpUi) => {
                    eprintln!("DumpUi is only supported on macOS");
                    std::process::exit(1);
                }
                None => {
                    // Default: the window app on macOS, the text list elsewhere
                    #[cfg(target_os = "macos")]
                    run_window_app();
                    #[cfg(not(target_os = "macos"))]
                    monitor::print_sessions_list();
                }
            }
        }
        #[cfg(target_os = "macos")]
        Some(Commands::App) => run_window_app(),
        #[cfg(not(target_os = "macos"))]
        Some(Commands::App) => {
            eprintln!("App is only supported on macOS");
            std::process::exit(1);
        }
        #[cfg(target_os = "macos")]
        Some(Commands::Notify {
            title,
            subtitle,
            message,
            sound,
            duration,
            width,
            height,
            position,
            margin,
            opacity,
            bgcolor,
        }) => {
            // Determine message: use -m if provided, otherwise read from stdin
            let (final_title, final_subtitle, final_message) = if let Some(m) = message {
                // Explicit message provided, use as-is
                (title, subtitle, m)
            } else {
                // Read stdin only when -m is not provided
                use std::io::Read;
                let mut stdin_buf = String::new();
                let _ = std::io::stdin().read_to_string(&mut stdin_buf);
                let stdin_content = stdin_buf.trim();

                if !stdin_content.is_empty() {
                    // Try to parse as hook JSON
                    if let Ok(hook_json) = serde_json::from_str::<serde_json::Value>(stdin_content)
                    {
                        if hook_json.get("hook_event_name").is_some() {
                            // It's a hook JSON, parse it nicely
                            parse_hook_notification(&hook_json, &title, &subtitle)
                        } else {
                            // Regular JSON, just display as message
                            (title, subtitle, stdin_content.to_string())
                        }
                    } else {
                        // Not JSON, use as plain message
                        (title, subtitle, stdin_content.to_string())
                    }
                } else {
                    eprintln!(
                        "{}: No message provided (use -m or pipe to stdin)",
                        "Error".red()
                    );
                    std::process::exit(1);
                }
            };

            let pos = match monitor::notification::Position::parse(&position) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("{}: {}", "Error".red(), e);
                    std::process::exit(1);
                }
            };
            let opts = monitor::notification::NotifyOptions {
                title: final_title,
                subtitle: final_subtitle,
                message: final_message,
                sound,
                duration_ms: duration,
                width: Some(width),
                height,
                position: pos,
                margin,
                opacity,
                bgcolor: Some(bgcolor),
                status: None,
            };
            if let Err(e) = monitor::notification::send_notify(opts) {
                eprintln!("{}: {}", "Error sending notification".red(), e);
                std::process::exit(1);
            }
        }
        #[cfg(not(target_os = "macos"))]
        Some(Commands::Notify { .. }) => {
            eprintln!("Notify is only supported on macOS");
            std::process::exit(1);
        }
        None => {
            // Show help when no subcommand is provided
            use clap::CommandFactory;
            Cli::command().print_help().unwrap();
            println!();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_frontmatter_valid() {
        let content = r#"---
name: my-skill
description: This is a test skill
---

# Content here
"#;
        let (name, desc) = parse_frontmatter(content);
        assert_eq!(name, Some("my-skill".to_string()));
        assert_eq!(desc, Some("This is a test skill".to_string()));
    }

    #[test]
    fn test_parse_frontmatter_no_frontmatter() {
        let content = "# Just markdown\nNo frontmatter here";
        let (name, desc) = parse_frontmatter(content);
        assert_eq!(name, None);
        assert_eq!(desc, None);
    }

    #[test]
    fn test_parse_frontmatter_incomplete() {
        let content = "---\nname: test\n";
        let (name, desc) = parse_frontmatter(content);
        assert_eq!(name, None);
        assert_eq!(desc, None);
    }

    #[test]
    fn test_parse_frontmatter_name_only() {
        let content = r#"---
name: agent-name
---
"#;
        let (name, desc) = parse_frontmatter(content);
        assert_eq!(name, Some("agent-name".to_string()));
        assert_eq!(desc, None);
    }

    #[test]
    fn test_get_project_info_nonexistent() {
        let info = get_project_info("/nonexistent/path");
        assert!(!info.exists);
        assert!(info.skills.is_empty());
        assert!(info.agents.is_empty());
    }

    #[test]
    fn test_normalize_git_url() {
        assert_eq!(
            normalize_git_url("https://github.com/user/repo.git"),
            "https://github.com/user/repo"
        );
        assert_eq!(
            normalize_git_url("https://github.com/user/repo"),
            "https://github.com/user/repo"
        );
        assert_eq!(
            normalize_git_url("HTTPS://GitHub.com/User/Repo.GIT"),
            "https://github.com/user/repo"
        );
    }

    #[test]
    fn test_truncate_str() {
        assert_eq!(truncate_str("hello", 10), "hello");
        assert_eq!(truncate_str("hello world", 5), "hello...");
        assert_eq!(truncate_str("", 5), "");
        assert_eq!(truncate_str("abc", 3), "abc");
        assert_eq!(truncate_str("abcd", 3), "abc...");
    }

    #[test]
    fn test_truncate_str_unicode() {
        assert_eq!(truncate_str("こんにちは", 3), "こんに...");
        assert_eq!(truncate_str("日本語", 5), "日本語");
    }

    #[test]
    fn test_is_path_disabled_prefix() {
        let patterns = vec!["/tmp/".to_string(), "/var/log".to_string()];
        assert!(is_path_disabled("/tmp/foo", &patterns));
        assert!(is_path_disabled("/var/log/syslog", &patterns));
        assert!(!is_path_disabled("/home/user", &patterns));
    }

    #[test]
    fn test_is_path_disabled_glob() {
        let patterns = vec!["*.tmp".to_string(), "/home/*/Downloads/*".to_string()];
        assert!(is_path_disabled("file.tmp", &patterns));
        assert!(is_path_disabled("/home/user/Downloads/file.zip", &patterns));
        assert!(!is_path_disabled(
            "/home/user/Documents/file.txt",
            &patterns
        ));
    }

    #[test]
    fn test_format_duration_seconds() {
        assert_eq!(format_duration(chrono::Duration::seconds(0)), "0s");
        assert_eq!(format_duration(chrono::Duration::seconds(30)), "30s");
        assert_eq!(format_duration(chrono::Duration::seconds(59)), "59s");
    }

    #[test]
    fn test_format_duration_minutes() {
        assert_eq!(format_duration(chrono::Duration::seconds(60)), "1m 0s");
        assert_eq!(format_duration(chrono::Duration::seconds(90)), "1m 30s");
        assert_eq!(format_duration(chrono::Duration::seconds(3599)), "59m 59s");
    }

    #[test]
    fn test_format_duration_hours() {
        assert_eq!(format_duration(chrono::Duration::seconds(3600)), "1h 0m");
        assert_eq!(format_duration(chrono::Duration::seconds(3660)), "1h 1m");
        assert_eq!(format_duration(chrono::Duration::seconds(7200)), "2h 0m");
    }

    #[test]
    fn test_is_empty_mcp_json() {
        use serde_json::json;
        // empty mcpServers object -> empty
        assert!(is_empty_mcp_json(&json!({"mcpServers": {}})));
        // totally empty object -> empty
        assert!(is_empty_mcp_json(&json!({})));
        // has a server -> not empty
        assert!(!is_empty_mcp_json(
            &json!({"mcpServers": {"foo": {"command": "x"}}})
        ));
        // empty mcpServers but another top-level key -> not empty (intentional config)
        assert!(!is_empty_mcp_json(
            &json!({"mcpServers": {}, "other": true})
        ));
        // non-object -> not empty
        assert!(!is_empty_mcp_json(&json!("nope")));
    }

    #[test]
    fn test_stale_names() {
        use std::collections::HashSet;
        let live: HashSet<String> = ["alive".to_string()].into_iter().collect();
        let approvals = vec![
            "alive".to_string(), // in live set -> kept
            "ghost".to_string(), // not in live set -> stale
        ];
        let stale = stale_names(&approvals, &live);
        assert_eq!(stale, vec!["ghost".to_string()]);

        // empty approvals -> nothing stale
        assert!(stale_names(&[], &live).is_empty());
    }

    #[test]
    fn test_filter_dead_paths() {
        let paths = vec![
            "/exists/a".to_string(),
            "/gone/b".to_string(),
            "/exists/c".to_string(),
        ];
        // predicate: only /exists/* paths "exist"
        let dead = filter_dead_paths(&paths, |p| p.starts_with("/exists/"));
        assert_eq!(dead, vec!["/gone/b".to_string()]);
    }

    #[test]
    fn test_remove_mcp_server_key() {
        use serde_json::json;
        // removing an existing key returns true and drops it
        let mut v = json!({"mcpServers": {"notion": {"type": "http"}, "keep": {}}});
        assert!(remove_mcp_server_key(&mut v, "notion"));
        assert_eq!(v, json!({"mcpServers": {"keep": {}}}));

        // removing a missing key returns false, leaves it unchanged
        let mut v2 = json!({"mcpServers": {"keep": {}}});
        assert!(!remove_mcp_server_key(&mut v2, "nope"));
        assert_eq!(v2, json!({"mcpServers": {"keep": {}}}));

        // removing the last key leaves an empty object that is_empty_mcp_json flags
        let mut v3 = json!({"mcpServers": {"only": {}}});
        assert!(remove_mcp_server_key(&mut v3, "only"));
        assert!(is_empty_mcp_json(&v3));

        // no mcpServers object -> false
        let mut v4 = json!({"other": true});
        assert!(!remove_mcp_server_key(&mut v4, "x"));
    }

    #[test]
    fn test_skill_match_keys() {
        // dir == name -> single key
        assert_eq!(
            skill_match_keys("foo", Some("foo")),
            vec!["foo".to_string()]
        );
        // dir != name -> both
        assert_eq!(
            skill_match_keys("dir-name", Some("Display Name")),
            vec!["dir-name".to_string(), "Display Name".to_string()]
        );
        // no frontmatter name -> just dir
        assert_eq!(skill_match_keys("foo", None), vec!["foo".to_string()]);
    }

    #[test]
    fn test_skill_name_tail() {
        assert_eq!(skill_name_tail("foo"), "foo");
        assert_eq!(
            skill_name_tail("superpowers:brainstorming"),
            "brainstorming"
        );
        assert_eq!(
            skill_name_tail("lambda-zip.release-lambda-function"),
            "release-lambda-function"
        );
    }

    #[test]
    fn test_firing_status() {
        use chrono::{TimeZone, Utc};
        let now = Utc.with_ymd_and_hms(2026, 5, 1, 0, 0, 0).unwrap();
        assert_eq!(firing_status(None, now, 90), "never");
        // 100 days ago -> stale (>90)
        let old = Utc.with_ymd_and_hms(2026, 1, 21, 0, 0, 0).unwrap();
        assert_eq!(firing_status(Some(old), now, 90), "stale");
        // 10 days ago -> active
        let recent = Utc.with_ymd_and_hms(2026, 4, 21, 0, 0, 0).unwrap();
        assert_eq!(firing_status(Some(recent), now, 90), "active");
    }

    #[test]
    fn test_is_mcp_dupe_excluded() {
        let v = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect::<Vec<_>>();

        // no patterns -> nothing excluded
        assert!(!is_mcp_dupe_excluded("backlog", &[]));
        // exact name
        assert!(is_mcp_dupe_excluded("backlog", &v(&["backlog"])));
        // wildcard-free pattern does not match a longer name
        assert!(!is_mcp_dupe_excluded("backlog-dev", &v(&["backlog"])));
        // glob
        assert!(is_mcp_dupe_excluded("dev-zabbix", &v(&["*zabbix"])));
    }

    #[test]
    fn test_resolve_mcp_name() {
        let names: std::collections::BTreeSet<String> = ["zabbix", "dev-zabbix", "context7"]
            .iter()
            .map(|s| s.to_string())
            .collect();

        // an exact name wins even when it is also a substring of another
        assert_eq!(resolve_mcp_name(&names, "zabbix"), Ok("zabbix".to_string()));
        // a unique case-insensitive substring resolves
        assert_eq!(
            resolve_mcp_name(&names, "CONTEXT"),
            Ok("context7".to_string())
        );
        // several matches are returned as candidates, never narrowed
        assert_eq!(
            resolve_mcp_name(&names, "zab"),
            Err(vec!["dev-zabbix".to_string(), "zabbix".to_string()])
        );
        assert_eq!(resolve_mcp_name(&names, "nope"), Err(vec![]));
    }

    #[test]
    fn test_mask_mcp_config() {
        let config = serde_json::json!({
            "command": "uvx",
            "env": {"TOKEN": "secret", "REGION": "${AWS_REGION}"},
            "headers": {"Authorization": "Bearer abc"},
        });
        let masked = mask_mcp_config(&config, false);
        assert_eq!(masked["env"]["TOKEN"], "***");
        // a bare ${VAR} reference carries no secret and stays readable
        assert_eq!(masked["env"]["REGION"], "${AWS_REGION}");
        assert_eq!(masked["headers"]["Authorization"], "***");
        assert_eq!(masked["command"], "uvx");
        assert_eq!(mask_mcp_config(&config, true), config);
    }

    #[test]
    fn test_mcpjson_approval() {
        let local = serde_json::json!({
            "enabledMcpjsonServers": ["a", "both"],
            "disabledMcpjsonServers": ["b", "both"],
        });
        let user = serde_json::json!({"enableAllProjectMcpServers": true});

        assert_eq!(mcpjson_approval(&[&local], "a"), "approved");
        assert_eq!(mcpjson_approval(&[&local], "b"), "rejected");
        // a rejection wins over an approval of the same name
        assert_eq!(mcpjson_approval(&[&local], "both"), "rejected");
        assert_eq!(mcpjson_approval(&[&local], "c"), "pending");
        assert_eq!(
            mcpjson_approval(&[&local, &user], "c"),
            "approved (enableAllProjectMcpServers)"
        );
        // enable-all does not override an explicit rejection
        assert_eq!(mcpjson_approval(&[&local, &user], "b"), "rejected");
    }

    #[test]
    fn test_mcp_tool_prefix_and_permission_rules() {
        assert_eq!(mcp_tool_prefix("aws-mcp", None), "mcp__aws-mcp");
        assert_eq!(
            mcp_tool_prefix("slack", Some("slack")),
            "mcp__plugin_slack_slack"
        );
        assert_eq!(mcp_tool_prefix("claude.ai FMP", None), "mcp__claude_ai_FMP");

        let settings = serde_json::json!({"permissions": {
            "allow": ["mcp__aws-mcp__search", "mcp__aws-mcp-dev__search", "mcp__aws-mcp"],
            "deny": ["mcp__aws-mcp__delete", "Bash(rm:*)"],
        }});
        let rules = mcp_permission_rules(&settings, &["mcp__aws-mcp".to_string()]);
        let got: Vec<(&str, &str)> = rules
            .iter()
            .map(|r| (r.list.as_str(), r.rule.as_str()))
            .collect();
        // a server whose name only shares a prefix (aws-mcp-dev) is not swept in
        assert_eq!(
            got,
            vec![
                ("allow", "mcp__aws-mcp__search"),
                ("allow", "mcp__aws-mcp"),
                ("deny", "mcp__aws-mcp__delete"),
            ]
        );
    }

    #[test]
    fn test_mcp_config_lines() {
        let config = serde_json::json!({
            "type": "stdio",
            "command": "npx",
            "args": ["-y", "pkg", "a b"],
            "env": {"A": "1", "B": "2"},
        });
        assert_eq!(
            mcp_config_lines(&config),
            vec![
                ("type".to_string(), "stdio".to_string()),
                ("command".to_string(), "npx -y pkg 'a b'".to_string()),
                ("env".to_string(), "A=1".to_string()),
                (String::new(), "B=2".to_string()),
            ]
        );
    }

    #[test]
    fn test_is_skill_excluded() {
        let v = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let dir = Path::new("/home/me/.claude/skills/foo");

        // no patterns -> nothing excluded
        assert!(!is_skill_excluded(dir, &v(&["foo"]), &[]));

        // exact match on the directory name
        assert!(is_skill_excluded(dir, &v(&["foo"]), &v(&["foo"])));
        assert!(!is_skill_excluded(dir, &v(&["foo"]), &v(&["bar"])));

        // exact match, not prefix: "git" must not swallow "github-helper"
        assert!(!is_skill_excluded(
            dir,
            &v(&["github-helper"]),
            &v(&["git"])
        ));

        // glob match
        assert!(is_skill_excluded(
            dir,
            &v(&["slack-digest"]),
            &v(&["slack-*"])
        ));
        assert!(!is_skill_excluded(
            dir,
            &v(&["notion-search"]),
            &v(&["slack-*"])
        ));

        // frontmatter name matches even when the directory name does not
        assert!(is_skill_excluded(
            dir,
            &v(&["dir-name", "frontmatter-name"]),
            &v(&["frontmatter-name"])
        ));

        // any pattern in the list may match
        assert!(is_skill_excluded(dir, &v(&["foo"]), &v(&["bar", "foo"])));
    }

    #[test]
    fn test_is_skill_excluded_by_path() {
        let v = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let keys = v(&["triggering-vrp-route-creation"]);
        let work = Path::new(
            "/home/me/.ghq/github.com/kiicorp/vrp-sfn/.claude/skills/triggering-vrp-route-creation",
        );
        let own = Path::new(
            "/home/me/.ghq/github.com/tmtk75/cckit/.claude/skills/triggering-vrp-route-creation",
        );

        // a pattern containing "/" matches the skill directory path, anchored anywhere
        assert!(is_skill_excluded(
            work,
            &keys,
            &v(&["github.com/kiicorp/**"])
        ));
        assert!(!is_skill_excluded(
            own,
            &keys,
            &v(&["github.com/kiicorp/**"])
        ));

        // a leading "~/" expands to the home directory
        let home = dirs::home_dir().unwrap();
        let under_home = home.join(".ghq/github.com/kiicorp/isms/.claude/skills/audit");
        assert!(is_skill_excluded(
            &under_home,
            &v(&["audit"]),
            &v(&["~/.ghq/github.com/kiicorp/**"])
        ));

        // an absolute pattern is anchored at the root
        assert!(is_skill_excluded(
            work,
            &keys,
            &v(&["/home/me/.ghq/github.com/kiicorp/**"])
        ));
        assert!(!is_skill_excluded(
            work,
            &keys,
            &v(&["/elsewhere/github.com/kiicorp/**"])
        ));

        // a name pattern must not accidentally match part of the path
        assert!(!is_skill_excluded(work, &keys, &v(&["vrp-sfn"])));
    }

    #[test]
    fn test_trash_dest() {
        use std::collections::HashSet;
        let trash = Path::new("/trash");

        // no collision
        let taken: HashSet<String> = HashSet::new();
        assert_eq!(
            trash_dest(trash, "foo", |p| taken
                .contains(&p.to_string_lossy().to_string())),
            Path::new("/trash/foo")
        );

        // collision on foo -> foo-2
        let taken: HashSet<String> = ["/trash/foo".to_string()].into_iter().collect();
        assert_eq!(
            trash_dest(trash, "foo", |p| taken
                .contains(&p.to_string_lossy().to_string())),
            Path::new("/trash/foo-2")
        );

        // collision on foo and foo-2 -> foo-3
        let taken: HashSet<String> = ["/trash/foo".to_string(), "/trash/foo-2".to_string()]
            .into_iter()
            .collect();
        assert_eq!(
            trash_dest(trash, "foo", |p| taken
                .contains(&p.to_string_lossy().to_string())),
            Path::new("/trash/foo-3")
        );
    }

    #[test]
    fn test_is_path_disabled() {
        // prefix match
        assert!(is_path_disabled("/abs/foo/bar", &["/abs/foo".to_string()]));
        // glob match
        assert!(is_path_disabled(
            "/x/my-biz-workspace/projects/corona/echonet-lite",
            &["*/my-biz-workspace/projects/*".to_string()]
        ));
        // non-match
        assert!(!is_path_disabled("/abs/other", &["/abs/foo".to_string()]));
        // empty patterns
        assert!(!is_path_disabled("/abs/foo", &[]));

        // tilde-expanded pattern matches the corresponding absolute path
        if let Some(home) = dirs::home_dir() {
            let abs = format!("{}/.ghq/proj", home.to_string_lossy());
            assert!(is_path_disabled(&abs, &["~/.ghq/proj".to_string()]));
            assert!(!is_path_disabled(
                &format!("{}/.ghq/other", home.to_string_lossy()),
                &["~/.ghq/proj".to_string()]
            ));
        }
    }
}

#[cfg(test)]
mod alias_tests {
    use super::*;
    use clap::CommandFactory;

    fn parse(argv: &[&str]) -> Cli {
        Cli::try_parse_from(argv).unwrap_or_else(|e| panic!("{argv:?} did not parse: {e}"))
    }

    #[test]
    fn the_command_tree_has_no_conflicting_names_or_aliases() {
        Cli::command().debug_assert();
    }

    #[test]
    fn bookmarking_the_current_session_fits_in_four_words() {
        // `cckit s b s -c "something"` is the whole point of the aliases: the command
        // typed most often should not also be the longest one to type.
        let cli = parse(&["cckit", "s", "b", "s", "-c", "something"]);
        let Some(Commands::Session {
            command:
                Some(SessionCommands::Bookmark {
                    command:
                        BookmarkCommands::Set {
                            session_id,
                            name,
                            current,
                            tags,
                        },
                }),
        }) = cli.command
        else {
            panic!("the short form did not reach `session bookmark set`");
        };
        assert!(current);
        // With --current the lone positional reads as a name, which `run_set` sorts out.
        assert_eq!(session_id.as_deref(), Some("something"));
        assert_eq!(name, None);
        assert!(tags.is_empty());
    }

    #[test]
    fn the_top_level_aliases_land_on_the_commands_they_abbreviate() {
        assert!(matches!(
            parse(&["cckit", "s"]).command,
            Some(Commands::Session { .. })
        ));
        assert!(matches!(
            parse(&["cckit", "sk", "ls"]).command,
            Some(Commands::Skill { .. })
        ));
        assert!(matches!(
            parse(&["cckit", "mc", "ls"]).command,
            Some(Commands::Mcp { .. })
        ));
        assert!(matches!(
            parse(&["cckit", "mon"]).command,
            Some(Commands::Monitor { .. })
        ));
        assert!(matches!(
            parse(&["cckit", "a", "ls"]).command,
            Some(Commands::Agent { .. })
        ));
        assert!(matches!(
            parse(&["cckit", "mk", "summary", "."]).command,
            Some(Commands::Marketplace { .. })
        ));
        assert!(matches!(
            parse(&["cckit", "u", "--json"]).command,
            Some(Commands::Usage { json: true })
        ));
    }

    #[test]
    fn the_session_aliases_land_on_the_commands_they_abbreviate() {
        let session = |argv: &[&str]| match parse(argv).command {
            Some(Commands::Session { command }) => command,
            _ => panic!("{argv:?} is not a session command"),
        };
        assert!(matches!(
            session(&["cckit", "s", "l"]),
            Some(SessionCommands::Ls)
        ));
        assert!(matches!(
            session(&["cckit", "s", "s"]),
            Some(SessionCommands::Search { .. })
        ));
        assert!(matches!(
            session(&["cckit", "s", "r"]),
            Some(SessionCommands::Recent { .. })
        ));
        assert!(matches!(
            session(&["cckit", "s", "b", "l"]),
            Some(SessionCommands::Bookmark { .. })
        ));
    }

    #[test]
    fn group_by_has_a_short_flag_and_one_letter_values() {
        let group_by = |argv: &[&str]| match parse(argv).command {
            Some(Commands::Session {
                command:
                    Some(SessionCommands::Bookmark {
                        command: BookmarkCommands::Ls { group_by, .. },
                    }),
            }) => group_by,
            _ => panic!("{argv:?} is not bookmark ls"),
        };
        assert_eq!(
            group_by(&["cckit", "s", "b", "l", "-g", "t"]),
            Some(GroupByArg::Tag)
        );
        assert_eq!(
            group_by(&["cckit", "s", "b", "l", "-g", "p"]),
            Some(GroupByArg::Path)
        );
        assert_eq!(
            group_by(&["cckit", "s", "b", "l", "--group-by", "tag"]),
            Some(GroupByArg::Tag)
        );
        assert_eq!(group_by(&["cckit", "s", "b", "l"]), None);
    }

    #[test]
    fn recent_is_a_bare_flag_with_a_short_form() {
        let recent = |argv: &[&str]| match parse(argv).command {
            Some(Commands::Session {
                command:
                    Some(SessionCommands::Bookmark {
                        command: BookmarkCommands::Ls { recent, .. },
                    }),
            }) => recent,
            _ => panic!("{argv:?} is not bookmark ls"),
        };
        assert!(recent(&["cckit", "s", "b", "l", "-r"]));
        assert!(recent(&["cckit", "s", "b", "l", "--recent"]));
        assert!(!recent(&["cckit", "s", "b", "l"]));
    }

    #[test]
    fn the_bookmark_aliases_land_on_the_commands_they_abbreviate() {
        let bookmark = |argv: &[&str]| match parse(argv).command {
            Some(Commands::Session {
                command: Some(SessionCommands::Bookmark { command }),
            }) => command,
            _ => panic!("{argv:?} is not a bookmark command"),
        };
        assert!(matches!(
            bookmark(&["cckit", "s", "b", "l"]),
            BookmarkCommands::Ls { .. }
        ));
        assert!(matches!(
            bookmark(&["cckit", "s", "b", "i", "auth"]),
            BookmarkCommands::Id { .. }
        ));
        assert!(matches!(
            bookmark(&["cckit", "s", "b", "t", "7568", "cckit"]),
            BookmarkCommands::Tag { .. }
        ));
        assert!(matches!(
            bookmark(&["cckit", "s", "b", "u", "-c", "--tag", "infra"]),
            BookmarkCommands::Update { current: true, .. }
        ));
    }

    #[test]
    fn listing_is_spelled_l_wherever_a_command_lists_things() {
        assert!(matches!(
            parse(&["cckit", "l"]).command,
            Some(Commands::Ls { .. })
        ));
        assert!(matches!(
            parse(&["cckit", "sk", "l"]).command,
            Some(Commands::Skill {
                command: SkillCommands::Ls { .. }
            })
        ));
        assert!(matches!(
            parse(&["cckit", "mc", "l"]).command,
            Some(Commands::Mcp {
                command: McpCommands::Ls { .. }
            })
        ));
        assert!(matches!(
            parse(&["cckit", "a", "l"]).command,
            Some(Commands::Agent {
                command: AgentCommands::Ls { .. }
            })
        ));
        assert!(matches!(
            parse(&["cckit", "mon", "l"]).command,
            Some(Commands::Monitor {
                command: Some(MonitorCommands::Ls { .. })
            })
        ));
    }

    #[test]
    fn commands_that_change_the_machine_keep_their_full_name() {
        // A mistyped `session i` must not install hooks, and a mistyped `session u` must
        // not tear them out. These are rare enough that spelling them costs nothing.
        for argv in [
            ["cckit", "s", "i"],
            ["cckit", "s", "u"],
            ["cckit", "s", "h"],
            ["cckit", "s", "f"],
            // `restore --execute` types into tmux panes.
            ["cckit", "s", "re"],
        ] {
            assert!(
                Cli::try_parse_from(argv).is_err(),
                "{argv:?} should not be a valid short form"
            );
        }
    }

    #[test]
    fn the_full_names_still_work() {
        assert!(matches!(
            parse(&["cckit", "session", "bookmark", "set", "--current", "x"]).command,
            Some(Commands::Session {
                command: Some(SessionCommands::Bookmark {
                    command: BookmarkCommands::Set { current: true, .. }
                })
            })
        ));
        assert!(matches!(
            parse(&["cckit", "marketplace", "doctor", "."]).command,
            Some(Commands::Marketplace { .. })
        ));
        assert!(matches!(
            parse(&["cckit", "status"]).command,
            Some(Commands::Status)
        ));
    }
}
