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
# In the picker, enter resumes the bookmark and ctrl-o resumes it in a new jj
# workspace (see below).
#
# The session runs from the bookmark's recorded working directory. When that is
# a worktree (a Claude Code `.claude/worktrees/<name>` checkout, or any git
# linked worktree) the original checkout is used instead, because worktrees are
# throwaway and are often gone by the time a bookmark is picked. A colocated jj
# workspace is also a git linked worktree, but it is kept.
#
# When a Claude Code process (or a Codex TUI, found through the terminal cckit's
# hook recorded for the thread) already holds the session, it is focused instead of
# starting a second one. Its tmux window and pane are selected, then the Ghostty
# tab showing its tmux session is brought forward (`cckit session focus`, which
# matches tab titles against the session name). When no tab shows that tmux
# session, or the tab cannot be brought forward, it fails and says where the
# pane is: moving this terminal there instead would leave the session it shows
# now without a terminal. A running session outside tmux cannot be focused, so
# nothing starts.
#
# A session that is not running goes back to the tmux pane it was bookmarked
# in (`bookmark set` records it): when that pane still sits in the recorded
# tmux session and window at a shell prompt, the resume command is typed into
# it and the pane is focused as above. Pane ids are renumbered when the tmux
# server restarts, so when the pane no longer matches, an idle pane in the
# recorded window and the session's directory is used (the window survives a
# tmux-resurrect restore), then one elsewhere in that tmux session (the window
# may have moved since the bookmark was written), then a new window in that
# tmux session. A bookmark
# with no recorded pane, or whose tmux session is gone, uses an idle pane in
# the session's directory. Otherwise, or when the pane is the one this runs
# in, the session starts right here as before.
#
# When other live Claude Code sessions already work in the jj checkout the
# session resumes in, two agents would share one working copy. At a terminal
# it then offers a new jj workspace, prefilled as ~/<checkout>-<bookmark name>
# to accept, edit, or clear (clearing resumes in place as before), creates it
# with `jj workspace add` (a path that already is a workspace of the checkout
# is used as it is), records it with `bookmark update --cwd` so the next
# resume goes there too, and resumes in it. This holds for a Codex thread as
# well, but the other sessions are found through Claude Code's registry only,
# so a Codex TUI in the checkout does not count.
#
# ctrl-o makes the same offer whether or not the checkout is busy. Since moving
# was asked for, a directory that is gone or not a jj checkout, or no jj,
# is an error rather than a resume in place. A running session is not moved,
# since that would start a second process on it: it says to quit it first and
# is focused as above.
#
# Requires: cckit, fzf, jq. tmux for focusing a running session or going back
# to the pane a session was bookmarked in. jj for the workspace offer.

# Print the directory to resume in for a recorded cwd.
_cckit_bookmark_resolve_dir() {
  local dir=$1 common

  # Claude Code worktrees live under <repo>/.claude/worktrees/<name>. Strip the
  # suffix textually so this also works after the worktree has been removed.
  if [[ $dir == */.claude/worktrees/* ]]; then
    dir=${dir%%/.claude/worktrees/*}
  elif [[ -d $dir ]]; then
    # A git linked worktree: its common git dir belongs to the main checkout.
    # A colocated jj workspace is one too, but it is kept: it was made to be
    # worked in, not thrown away.
    common=$(git -C "$dir" rev-parse --path-format=absolute --git-common-dir 2>/dev/null)
    if [[ $common == */.git && $common != "$(git -C "$dir" rev-parse --absolute-git-dir 2>/dev/null)" &&
      ! -d $(git -C "$dir" rev-parse --show-toplevel 2>/dev/null)/.jj ]]; then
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

# Print the pids of live Claude Code processes, other than the session given,
# working in a checkout: their cwd is the root or below it. Claude Code
# worktrees under <root>/.claude/worktrees/ are separate checkouts and do not
# count.
_cckit_bookmark_others_in() {
  local root=${1:A} files=(~/.claude/sessions/*.json(N)) pid cwd
  (( $#files )) || return
  jq -r --arg id "$2" 'select(.sessionId != $id) | "\(.pid)\t\(.cwd)"' \
    "${files[@]}" 2>/dev/null |
    while IFS=$'\t' read -r pid cwd; do
      cwd=${cwd:A}
      [[ $cwd == "$root" || $cwd == "$root"/* ]] || continue
      [[ $cwd == "$root"/.claude/worktrees/* ]] && continue
      kill -0 "$pid" 2>/dev/null || continue
      print -r -- "$pid"
    done
}

# Whether a path is the root of one of a checkout's jj workspaces.
_cckit_bookmark_is_workspace_of() {
  local root=$1 ws=${2:A} r
  jj -R "$root" workspace list --ignore-working-copy -T 'self.root() ++ "\n"' 2>/dev/null |
    while read -r r; do
      [[ ${r:A} == "$ws" ]] && return 0
    done
  return 1
}

# Print the path to offer for a jj workspace of a checkout:
# ~/<checkout>-<bookmark name as a slug>, or the id's first 8 characters when
# the name has nothing usable (a Japanese name, say). When that path is taken
# by something other than a workspace of this checkout, which would be reused,
# the id is appended.
_cckit_bookmark_workspace_path() {
  setopt local_options extended_glob
  local root=$1 name=$2 id=$3 slug ws
  slug=${(L)name}
  slug=${${${slug//[^a-z0-9]##/-}#-}%-}
  ws=$HOME/${root:t}-${slug:-${id[1,8]}}
  [[ -e $ws ]] && ! _cckit_bookmark_is_workspace_of "$root" "$ws" && ws+=-${id[1,8]}
  print -r -- "$ws"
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
# bring forward the terminal tab showing its tmux session. Fails, naming the
# pane, when no tab shows it or the tab cannot be brought forward; this
# terminal is never moved there, since that would detach what it shows now.
_cckit_bookmark_show_pane() {
  local pane=$1 sess where err
  sess=$(tmux display-message -p -t "$pane" '#{session_name}')
  where=$(tmux display-message -p -t "$pane" '#{session_name}:#{window_index} #{pane_id}')
  tmux select-window -t "$pane" && tmux select-pane -t "$pane" || return
  # Already in that tmux session: selecting the pane was the whole move.
  [[ -n $TMUX && $(tmux display-message -p -t "$TMUX_PANE" '#{session_name}') == "$sess" ]] && return
  if [[ -z $(tmux list-clients -t "$sess" -F x 2>/dev/null) ]]; then
    print -u2 "cckit-bookmark-resume: no terminal shows tmux session $sess; it is in $where"
    return 1
  fi
  err=$(NO_COLOR=1 cckit session focus "$sess" 2>&1 >/dev/null) && return
  print -u2 "cckit-bookmark-resume: could not bring forward the tab showing $sess; it is in $where (${err:-cckit session focus failed})"
  return 1
}

# Print a pane sitting at a shell prompt in the session's directory, or
# nothing. The search covers every pane, or only the window or tmux session
# named by a second argument (a tmux target such as `=work:2` or `=work`).
# When several qualify, a window named as the third argument wins (the window
# name recorded on the bookmark), then a window named after the directory
# (windows here are named per project), then the most recently used window,
# then the pane selected in its window. tmux keeps activity per window, not
# per pane, hence the last step.
_cckit_bookmark_pane_in_dir() {
  local dir=$1 scope=(-a) want=$3 id cmd cwd wname wact pactive named found=()
  # tmux forbids `:` in session names, so a target without one is a session.
  if [[ $2 == *:* ]]; then
    scope=(-t "$2")
  elif [[ -n $2 ]]; then
    scope=(-s -t "$2")
  fi
  [[ -d $dir ]] || return
  tmux list-panes "${scope[@]}" -F $'#{pane_id}\t#{pane_current_command}\t#{pane_current_path}\t#{window_name}\t#{window_activity}\t#{pane_active}' 2>/dev/null |
    while IFS=$'\t' read -r id cmd cwd wname wact pactive; do
      [[ -n $TMUX && $id == "$TMUX_PANE" ]] && continue
      [[ ${cmd#-} == (zsh|bash|fish|sh) ]] || continue
      # :A resolves symlinks, so /tmp and /private/tmp compare equal.
      [[ ${cwd:A} == ${dir:A} ]] || continue
      if [[ -n $want && $wname == "$want" ]]; then
        named=2
      elif [[ $wname == "${dir:t}" ]]; then
        named=1
      else
        named=0
      fi
      found+=("$named"$'\t'"$wact"$'\t'"$pactive"$'\t'"$id")
    done
  (( $#found )) || return
  print -rl -- "${found[@]}" | sort -t$'\t' -k1,1nr -k2,2nr -k3,3nr | head -n 1 | cut -f4
}

# Print "<pane> <how>" for where to start a resumed session, from the pane
# recorded on the bookmark, or nothing to start it in this shell. <how> says
# which rule picked it, in the order they are tried:
#
#   recorded  the recorded pane, still in the recorded session and window
#   window    another pane in the recorded window, in the session's directory
#   session   a pane elsewhere in the recorded session, in the directory
#   new       a new window in the recorded session
#   dir       a pane in the session's directory anywhere (no usable record)
#
# Pane ids are renumbered whenever the tmux server restarts, while session and
# window survive a tmux-resurrect restore, so the pane id is trusted only where
# session and window still agree, and the window is searched when it does not.
# The recorded window index goes stale too: it is taken when the bookmark is
# written, and a window moved since (renumbered, say) leaves it pointing at
# another window or none, so the rest of the session is searched before a new
# window is opened, preferring the recorded window name. A pane is reused only
# at a shell prompt, since typing into anything else would feed the command to
# that program.
_cckit_bookmark_launch_pane() {
  local pane=$1 sess=$2 win=$3 dir=$4 wname=$5 cmd found
  if [[ -z $sess ]] || ! tmux has-session -t "=$sess" 2>/dev/null; then
    found=$(_cckit_bookmark_pane_in_dir "$dir")
    [[ -n $found ]] && print -r -- "$found dir"
    return
  fi
  if _cckit_bookmark_pane_exists "$pane" &&
    [[ $(tmux display-message -p -t "$pane" '#{session_name}:#{window_index}') == "$sess:$win" ]]; then
    # The pane this runs in: start right here.
    [[ -n $TMUX && $pane == "$TMUX_PANE" ]] && return
    cmd=$(tmux display-message -p -t "$pane" '#{pane_current_command}')
    if [[ ${cmd#-} == (zsh|bash|fish|sh) ]]; then
      print -r -- "$pane recorded"
      return
    fi
  fi
  if [[ -n $win ]]; then
    found=$(_cckit_bookmark_pane_in_dir "$dir" "=$sess:$win")
    if [[ -n $found ]]; then
      print -r -- "$found window"
      return
    fi
  fi
  found=$(_cckit_bookmark_pane_in_dir "$dir" "=$sess" "$wname")
  if [[ -n $found ]]; then
    print -r -- "$found session"
    return
  fi
  if [[ -d $dir ]]; then
    found=$(tmux new-window -d -P -F '#{pane_id}' -t "=$sess:" -c "$dir")
  else
    found=$(tmux new-window -d -P -F '#{pane_id}' -t "=$sess:")
  fi
  [[ -n $found ]] && print -r -- "$found new"
}

cckit-bookmark-resume() {
  local json line id rec name tags cwd dir agent live pid pane sess bold dim mag rst
  local tpane tsess twin twname launch how keys root ws out key offer others=()
  local help=$'enter   再開する。動いているセッションは起動せず、その pane に移る\nctrl-o  新しい jj workspace（~/<repo>-<名前>、編集できる）で再開し、その場所を記録する\n[tmux]  記録した tmux の pane で起動する（ctrl-o のときも）\n?       詳しいルール' rules
  read -r -d '' rules <<'EOF'
どのディレクトリで再開するか
  worktree（.claude/worktrees/<name> や git の
  linked worktree）なら元のチェックアウトで再開
  する。jj の workspace はそのまま使う。

すでに動いているとき
  新しく起動せず、その pane に移る（移り方は下の
  「画面が移るかどうか」）。tmux の外で動いている
  ときは何もしない。

動いていないとき、どこで起動するか（上から順に）
  1. 記録した pane。同じ tmux セッションと window
     に残っていて、シェルのプロンプトで待っている
  2. その window の中で、同じディレクトリにいる
     空いた pane
  3. その tmux セッションの他の window で、同じ
     ディレクトリにいる空いた pane。記録した
     window 名の window を優先する（window の番号
     は記録した後に変わることがある）
  4. その tmux セッションに開く新しい window
  5. 記録がない、または tmux セッションが消えて
     いるとき、同じディレクトリにいる空いた pane
  6. それ以外、または選ばれた pane がこの pane
     のときは、ここ

画面が移るかどうか
  ここで起動するときは移らない。tmux の pane なら、
  同じ tmux セッションの中からはその pane に切り
  替わる。別のセッションなら、Ghostty でセッショ
  ン名がタイトルに出ているタブを前に出す。その
  セッションを表示している端末がない、またはタブ
  が見つからないときは、場所を表示して止まる。こ
  のとき、動いていなかったセッションはもうその
  pane で起動している。

新しい jj workspace
  同じ jj チェックアウトで別の Claude Code セッ
  ションが動いているとき、または ctrl-o で勧める。
  Codex のセッションは数えない。

Codex
  id が ~/.codex/sessions にあるブックマークは
  codex resume で再開する。
EOF
  json=$(cckit session bookmark ls --json) || return
  # [tmux] marks a bookmark that knows its pane, so it is clear beforehand
  # which ones will go back there; same-width blanks keep the names aligned.
  # The session id ends the row, and is read back from there.
  # The comment stays outside $(...): zsh re-parses that body when it runs,
  # and an interactive shell without interactive_comments would run a `#`
  # line there as a command, cutting the pipe.
  line=$(
    print -r -- "$json" |
      jq -r --arg home "$HOME" '.[] |
        [ ((if .tmux then "[tmux]" else "      " end) + "  " +
           (.name // "") + "  " + (.tags | map("#" + .) | join(" "))),
          (.cwd | sub("^" + $home; "~")),
          .session_id ] | @tsv' |
      CCKIT_BOOKMARK_RULES=$rules fzf --delimiter=$'\t' --tabstop=40 --no-sort \
          --query="${1:-}" --prompt='bookmark> ' --expect=ctrl-o \
          --header="$help" --preview='printf "%s\n" "$CCKIT_BOOKMARK_RULES"' \
          --preview-window=hidden,right,60 --bind='?:toggle-preview'
  ) || return

  # --expect puts the key on the first line, empty for enter.
  key=${line%%$'\n'*} line=${line#*$'\n'}
  [[ $key == ctrl-o ]] && offer=1
  id=${line##*$'\t'}
  # U+001F is not whitespace, so `read` keeps an empty name or tag field.
  rec=$(print -r -- "$json" | jq -r --arg id "$id" '.[] | select(.session_id == $id) |
    [ (.name // ""), (.tags | map("#" + .) | join(" ")), .cwd,
      (.tmux.pane // ""), (.tmux.session // ""), (.tmux.window // ""),
      (.tmux.window_name // "") ] | join("\u001f")')
  IFS=$'\x1f' read -r name tags cwd tpane tsess twin twname <<< "$rec"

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
    [[ -n $offer ]] &&
      print -u2 "cckit-bookmark-resume: running (pid $pid${pane:+, tmux pane $pane}); quit it before moving it to a new jj workspace"
    if [[ -z $pane ]]; then
      print -u2 "cckit-bookmark-resume: already running outside tmux (pid $pid); not starting another"
      return 1
    fi
    sess=$(tmux display-message -p -t "$pane" '#{session_name}')
    print -r -- "  ${dim}live${rst} ${bold}tmux $sess $pane${rst} ${dim}(pid $pid)${rst}"
    _cckit_bookmark_show_pane "$pane"
    return
  fi

  # Another agent already working in this jj checkout would share its working
  # copy with this one, so offer a workspace of its own. Only asked at a
  # terminal, or on ctrl-o: a script reading stdin resumes in place as before.
  # `cd -q` keeps chpwd hooks from printing into $root.
  if [[ ( -t 0 || -n $offer ) && -d $dir ]] && (( $+commands[jj] )) &&
    root=$(cd -q "$dir" && jj workspace root --ignore-working-copy 2>/dev/null); then
    others=($(_cckit_bookmark_others_in "$root" "$id"))
  elif [[ -n $offer ]]; then
    if [[ ! -d $dir ]]; then
      print -u2 "cckit-bookmark-resume: cannot make a jj workspace: directory is gone: $dir"
    elif (( ! $+commands[jj] )); then
      print -u2 "cckit-bookmark-resume: cannot make a jj workspace: jj is not installed"
    else
      print -u2 "cckit-bookmark-resume: cannot make a jj workspace: not a jj checkout: $dir"
    fi
    return 1
  fi
  (( $#others )) && offer=1
  if [[ -n $offer ]]; then
    (( $#others )) &&
      print -r -- "  ${dim}busy${rst} $#others other session(s) in ${root/#$HOME/~} ${dim}(pid ${others[*]})${rst}"
    print -r -- "  ${dim}new jj workspace to resume in (clear the line to resume here, ^C to stop):${rst}"
    ws=$(_cckit_bookmark_workspace_path "$root" "$name" "$id")
    ws="${ws/#$HOME/~}"
    vared -p '  > ' ws || return 1
    if [[ -n $ws ]]; then
      [[ $ws == "~" || $ws == "~/"* ]] && ws=$HOME${ws#\~}
      ws=${ws:a}
      if _cckit_bookmark_is_workspace_of "$root" "$ws"; then
        how="jj workspace of ${root/#$HOME/~}, already there"
      elif out=$(jj -R "$root" workspace add "$ws" 2>&1); then
        how="new jj workspace of ${root/#$HOME/~}"
      else
        print -u2 "cckit-bookmark-resume: jj workspace add $ws failed:"
        print -ru2 -- "$out"
        return 1
      fi
      cckit session bookmark update "$id" --cwd "$ws" >/dev/null ||
        print -u2 "cckit-bookmark-resume: could not record $ws on the bookmark; resuming anyway"
      dir=$ws
      print -r -- "  ${dim}dir${rst} ${dir/#$HOME/~} ${dim}($how)${rst}"
    fi
  fi

  print -r -- "  ${dim}run${rst} ${bold}${agent[*]}${rst}"

  launch=$(_cckit_bookmark_launch_pane "$tpane" "$tsess" "$twin" "$dir" "$twname")
  how=${launch#* } launch=${launch%% *}
  if [[ -n $launch ]]; then
    sess=$(tmux display-message -p -t "$launch" '#{session_name}:#{window_index}')
    case $how in
      recorded) how="where it was bookmarked" ;;
      window) how="its window; the recorded pane $tpane is busy or gone" ;;
      session) how="its tmux session; nothing idle in the recorded window $tsess:$twin" ;;
      new) how="new window; nothing idle in $tsess in this directory" ;;
      dir) how="an idle pane in this directory" ;;
    esac
    print -r -- "  ${dim}in  ${rst} ${bold}tmux $sess $launch${rst} ${dim}($how)${rst}"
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
