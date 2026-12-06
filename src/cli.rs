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

    /// Show cckit status and file paths
    Status,

    /// Check cckit configuration health
    Doctor,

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

    /// Stop a Claude Code session's process and keep it on the list, to resume later
    #[command(after_help = "\
The claude process gets SIGTERM, which ends it as cleanly as quitting does, and the
session moves to <data_dir>/suspended.json with the tmux pane it ran in. The window app
keeps showing it (marked ⏸) and `session ls` lists it; `session resume` starts it again.
A session in the middle of a turn is refused unless --force. Claude Code only.")]
    Suspend {
        /// Leading part of the session id (the window app suspends the selected row with Cmd+S)
        session_id: String,
        #[arg(long, help = "Suspend even while a turn is in progress")]
        force: bool,
    },

    /// Resume a suspended session in the tmux pane it ran in (no id: list them)
    #[command(after_help = "\
Types `cd <dir> && claude --resume <id>` into the pane, which must sit at a shell prompt.
The pane is found the way `session restore` finds one, so this works after a reboot too.
The command-line flags the session was first started with are not carried over.")]
    Resume {
        /// Leading part of a suspended session's id
        session_id: Option<String>,
    },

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

#[derive(Deserialize)]
struct ClaudeConfig {
    projects: Option<HashMap<String, serde_json::Value>>,
}

#[derive(Deserialize, Default)]
struct ClamonConfig {
    #[serde(default)]
    disable_paths: Vec<String>,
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
                    let name = name.unwrap_or_else(|| {
                        path.file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .to_string()
                    });
                    results.push(SkillInfo { name, description });
                }
            }
        }
    }
    results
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
        Some(Commands::Status) => {
            status_command();
        }
        Some(Commands::Doctor) => {
            doctor_command();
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
                Some(SessionCommands::Suspend { session_id, force }) => {
                    if let Err(e) = monitor::suspend::run_suspend(&session_id, force) {
                        eprintln!("{}: {}", "Error".red(), e);
                        std::process::exit(1);
                    }
                }
                Some(SessionCommands::Resume { session_id }) => {
                    if let Err(e) = monitor::suspend::run_resume(session_id.as_deref()) {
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
            parse(&["cckit", "mon"]).command,
            Some(Commands::Monitor { .. })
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
            // `suspend` ends a process; `resume` types into a pane.
            ["cckit", "s", "su"],
            ["cckit", "s", "res"],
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
            parse(&["cckit", "status"]).command,
            Some(Commands::Status)
        ));
    }
}
