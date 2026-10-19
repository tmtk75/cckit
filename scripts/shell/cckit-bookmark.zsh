# Pick a cckit session bookmark with fzf and resume it.
#
# Source this file from ~/.zshrc (it must run in the current shell so that the
# `cd` sticks; a standalone script could not move the caller's directory):
#
#   source /path/to/cckit/scripts/shell/cckit-bookmark.zsh
#
# Usage:
#   cckit-bookmark-resume [QUERY]    QUERY pre-fills the fzf prompt
#
# The session runs from the bookmark's recorded working directory. When that is
# a worktree (a Claude Code `.claude/worktrees/<name>` checkout, or any git
# linked worktree) the original checkout is used instead, because worktrees are
# throwaway and are often gone by the time a bookmark is picked.
#
# When a Claude Code process (or a Codex TUI, found through the terminal cckit's
# hook recorded for the thread) already holds the session, it is focused instead of
# starting a second one. Its tmux window and pane are selected, then the Ghostty
# tab showing its tmux session is brought forward (`cckit session focus`, which
# matches tab titles against the session name). Only when no terminal shows that
# tmux session does the current client switch to it (or attach from outside
# tmux). A running session outside tmux cannot be focused, so nothing starts.
#
# A session that is not running goes back to the tmux pane it was bookmarked
# in (`bookmark set` records it): when that pane still exists and sits at a
# shell prompt, the resume command is typed into it and the pane is focused as
# above. When the pane is busy or gone but its tmux session is still there, a
# new window is opened in that session instead. A bookmark with no recorded
# pane (one written before panes were recorded) uses the pane at a shell prompt
# in the session's directory, when there is exactly one. Otherwise, or when the
# pane is the one this runs in, the session starts right here as before.
#
# Requires: cckit, fzf, jq. tmux for focusing a running session or going back
# to the pane a session was bookmarked in.

# Print the directory to resume in for a recorded cwd.
_cckit_bookmark_resolve_dir() {
  local dir=$1 common

  # Claude Code worktrees live under <repo>/.claude/worktrees/<name>. Strip the
  # suffix textually so this also works after the worktree has been removed.
  if [[ $dir == */.claude/worktrees/* ]]; then
    dir=${dir%%/.claude/worktrees/*}
  elif [[ -d $dir ]]; then
    # A git linked worktree: its common git dir belongs to the main checkout.
    common=$(git -C "$dir" rev-parse --path-format=absolute --git-common-dir 2>/dev/null)
    if [[ $common == */.git && $common != "$(git -C "$dir" rev-parse --absolute-git-dir 2>/dev/null)" ]]; then
      dir=${common%/.git}
    fi
  fi
  print -r -- "$dir"
}

# Print "<pid> <tmux pane id>" of a running Claude Code process holding the
# session, or nothing. Claude Code registers each process in
# ~/.claude/sessions/<pid>.json with a "tmux" field like "name:@1.%3"; the pane
# id is empty when the process does not run inside tmux.
_cckit_bookmark_live_session() {
  local files=(~/.claude/sessions/*.json(N)) pid pane
  (( $#files )) || return
  jq -r --arg id "$1" \
    'select(.sessionId == $id) | "\(.pid) \((.tmux // "") | sub("^[^%]*"; ""))"' \
    "${files[@]}" 2>/dev/null |
    while read -r pid pane; do
      # A crashed process can leave its file behind.
      kill -0 "$pid" 2>/dev/null || continue
      print -r -- "$pid $pane"
      return
    done
}

# Print "<pid> <tmux pane id>" of a running Codex TUI holding the thread, or
# nothing. The TUI hands its turns to a shared `codex app-server` daemon, so no
# process names the thread; cckit's hook records the TUI's terminal in
# sessions.json instead (`find_codex_tui_tty`), and a codex process still on
# that terminal is taken as the one holding it. A terminal back at its shell
# prompt has no codex process, so a thread that was quit reads as not running.
_cckit_bookmark_live_codex() {
  local store tty pid comm pane
  for store in ~/Library/Application\ Support/cckit/sessions.json \
    ~/.local/share/cckit/sessions.json; do
    [[ -f $store ]] && break
  done
  [[ -f $store ]] || return
  jq -r --arg id "$1" '[.sessions[] | select(.session_id == $id and .tty != "unknown")]
      | sort_by(.updated_at) | reverse | .[].tty' "$store" 2>/dev/null |
    while read -r tty; do
      ps -t "${tty#/dev/}" -o pid=,comm= 2>/dev/null |
        while read -r pid comm; do
          [[ ${comm:t} == codex* ]] || continue
          pane=$(tmux list-panes -a -F '#{pane_tty} #{pane_id}' 2>/dev/null |
            awk -v t="$tty" '$1 == t { print $2; exit }')
          print -r -- "$pid $pane"
          return
        done
    done
}

# Whether a tmux pane exists. display-message exits 0 for an unknown target, so
# compare the id instead.
_cckit_bookmark_pane_exists() {
  [[ -n $1 && $(tmux display-message -p -t "$1" '#{pane_id}' 2>/dev/null) == "$1" ]]
}

# Bring a tmux pane in front of the user: select its window and pane, then
# bring forward the terminal tab showing its tmux session, or move this client
# there when no tab shows it.
_cckit_bookmark_show_pane() {
  local pane=$1 sess
  sess=$(tmux display-message -p -t "$pane" '#{session_name}')
  tmux select-window -t "$pane" && tmux select-pane -t "$pane" || return
  # Already in that tmux session: selecting the pane was the whole move.
  [[ -n $TMUX && $(tmux display-message -p -t "$TMUX_PANE" '#{session_name}') == "$sess" ]] && return
  # Another terminal tab shows that session: bring the tab forward rather
  # than replacing what this tab shows.
  if [[ -n $(tmux list-clients -t "$sess" -F x 2>/dev/null) ]] &&
    cckit session focus "$sess" >/dev/null; then
    return
  fi
  if [[ -n $TMUX ]]; then
    tmux switch-client -t "$pane"
  else
    tmux attach-session -t "$pane"
  fi
}

# For a bookmark written before panes were recorded: print a pane sitting at a
# shell prompt in the session's directory, or nothing. When several qualify,
# a window named after the directory wins (windows here are named per project),
# then the most recently used window, then the pane selected in its window.
# tmux keeps activity per window, not per pane, hence the last step.
_cckit_bookmark_pane_in_dir() {
  local dir=$1 id cmd cwd wname wact pactive named found=()
  [[ -d $dir ]] || return
  tmux list-panes -a -F $'#{pane_id}\t#{pane_current_command}\t#{pane_current_path}\t#{window_name}\t#{window_activity}\t#{pane_active}' 2>/dev/null |
    while IFS=$'\t' read -r id cmd cwd wname wact pactive; do
      [[ -n $TMUX && $id == "$TMUX_PANE" ]] && continue
      [[ ${cmd#-} == (zsh|bash|fish|sh) ]] || continue
      # :A resolves symlinks, so /tmp and /private/tmp compare equal.
      [[ ${cwd:A} == ${dir:A} ]] || continue
      [[ $wname == "${dir:t}" ]] && named=1 || named=0
      found+=("$named"$'\t'"$wact"$'\t'"$pactive"$'\t'"$id")
    done
  (( $#found )) || return
  print -rl -- "${found[@]}" | sort -t$'\t' -k1,1nr -k2,2nr -k3,3nr | head -n 1 | cut -f4
}

# Print the pane to start a resumed session in, from the pane and tmux session
# recorded on the bookmark, or nothing to start it in this shell. The recorded
# pane is reused only at a shell prompt, since typing into anything else would
# feed the command to that program; its session name must also match, because
# pane ids restart from %0 when the tmux server does.
_cckit_bookmark_launch_pane() {
  local pane=$1 sess=$2 dir=$3 cmd
  if [[ -z $sess ]]; then
    _cckit_bookmark_pane_in_dir "$dir"
    return
  fi
  [[ -n $TMUX && $pane == "$TMUX_PANE" ]] && return
  if _cckit_bookmark_pane_exists "$pane" &&
    [[ $(tmux display-message -p -t "$pane" '#{session_name}') == "$sess" ]]; then
    cmd=$(tmux display-message -p -t "$pane" '#{pane_current_command}')
    if [[ ${cmd#-} == (zsh|bash|fish|sh) ]]; then
      print -r -- "$pane"
      return
    fi
  fi
  tmux has-session -t "=$sess" 2>/dev/null || return
  if [[ -d $dir ]]; then
    tmux new-window -d -P -F '#{pane_id}' -t "=$sess:" -c "$dir"
  else
    tmux new-window -d -P -F '#{pane_id}' -t "=$sess:"
  fi
}

cckit-bookmark-resume() {
  local json line id rec name tags cwd dir agent live pid pane sess bold dim mag rst
  local tpane tsess launch keys
  json=$(cckit session bookmark ls --json) || return
  # [tmux] marks a bookmark that knows its pane, so it is clear beforehand
  # which ones will go back there; same-width blanks keep the names aligned.
  # The comment stays outside $(...): zsh re-parses that body when it runs,
  # and an interactive shell without interactive_comments would run a `#`
  # line there as a command, cutting the pipe.
  line=$(
    print -r -- "$json" |
      jq -r --arg home "$HOME" '.[] |
        [ .session_id,
          ((if .tmux then "[tmux]" else "      " end) + "  " +
           (.name // "") + "  " + (.tags | map("#" + .) | join(" "))),
          (.cwd | sub("^" + $home; "~")) ] | @tsv' |
      fzf --delimiter=$'\t' --with-nth=2.. --tabstop=40 --no-sort \
          --query="${1:-}" --prompt='bookmark> '
  ) || return

  id=${line%%$'\t'*}
  # U+001F is not whitespace, so `read` keeps an empty name or tag field.
  rec=$(print -r -- "$json" | jq -r --arg id "$id" '.[] | select(.session_id == $id) |
    [ (.name // ""), (.tags | map("#" + .) | join(" ")), .cwd,
      (.tmux.pane // ""), (.tmux.session // "") ] | join("\u001f")')
  IFS=$'\x1f' read -r name tags cwd tpane tsess <<< "$rec"

  dir=$(_cckit_bookmark_resolve_dir "$cwd")

  # A bookmark may point at a Codex thread; its rollout file carries the id.
  if [[ -n $(find ~/.codex/sessions -name "*$id*" -print -quit 2>/dev/null) ]]; then
    agent=(codex resume "$id")
    live=$(_cckit_bookmark_live_codex "$id")
  else
    agent=(claude --resume "$id")
    live=$(_cckit_bookmark_live_session "$id")
  fi
  pid=${live%% *} pane=${live#* }
  # Drop a pane that has been closed since the process registered.
  _cckit_bookmark_pane_exists "$pane" || pane=

  if [[ -t 1 ]]; then
    bold=$'\e[1m' dim=$'\e[2m' mag=$'\e[35m' rst=$'\e[0m'
  fi
  print -r -- "${mag}★${name:-$id}${rst} ${mag}${tags}${rst}"
  print -r -- "  ${dim}id ${rst} $id"
  if [[ $dir != "$cwd" ]]; then
    print -r -- "  ${dim}dir${rst} ${dir/#$HOME/~} ${dim}(worktree: ${cwd/#$HOME/~})${rst}"
  else
    print -r -- "  ${dim}dir${rst} ${dir/#$HOME/~}"
  fi

  if [[ -n $live ]]; then
    if [[ -z $pane ]]; then
      print -u2 "cckit-bookmark-resume: already running outside tmux (pid $pid); not starting another"
      return 1
    fi
    sess=$(tmux display-message -p -t "$pane" '#{session_name}')
    print -r -- "  ${dim}live${rst} ${bold}tmux $sess $pane${rst} ${dim}(pid $pid)${rst}"
    _cckit_bookmark_show_pane "$pane"
    return
  fi

  print -r -- "  ${dim}run${rst} ${bold}${agent[*]}${rst}"

  launch=$(_cckit_bookmark_launch_pane "$tpane" "$tsess" "$dir")
  if [[ -n $launch ]]; then
    sess=$(tmux display-message -p -t "$launch" '#{session_name}:#{window_index}')
    if [[ $launch == "$tpane" ]]; then
      print -r -- "  ${dim}in  ${rst} ${bold}tmux $sess $launch${rst} ${dim}(where it was bookmarked)${rst}"
    elif [[ -z $tsess ]]; then
      print -r -- "  ${dim}in  ${rst} ${bold}tmux $sess $launch${rst} ${dim}(the idle pane in this directory)${rst}"
    else
      print -r -- "  ${dim}in  ${rst} ${bold}tmux $sess $launch${rst} ${dim}(new window; $tpane is busy or gone)${rst}"
    fi
    keys="${(j: :)${(q)agent[@]}}"
    if [[ -d $dir ]]; then
      keys="cd ${(q)dir} && $keys"
    else
      print -u2 "cckit-bookmark-resume: directory is gone: $dir"
    fi
    # -l sends the text literally, so nothing in it is read as a key name.
    tmux send-keys -t "$launch" -l -- "$keys" && tmux send-keys -t "$launch" Enter || return
    _cckit_bookmark_show_pane "$launch"
    return
  fi

  if [[ ! -d $dir ]]; then
    print -u2 "cckit-bookmark-resume: directory is gone: $dir (staying in $PWD)"
  else
    cd "$dir" || return
  fi

  "${agent[@]}"
}
