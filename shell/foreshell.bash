# foreshell.bash: AI next-command suggestions for bash.
#
# Readline can't draw ghost text, so in bash:
#   * →  at the end of the line completes what you've typed. Pressing → again goes
#     through the other options. This needs bash >= 4.
#   * bash 3.2 (macOS's /bin/bash) doesn't let plugins see the line, only bind a key to
#     fixed text. There the likeliest next command is a dim hint above the prompt, and
#     Ctrl-] fills it in.

[[ $- == *i* ]] || return 0
[[ -n ${_FORESHELL_LOADED:-} ]] && return 0
_FORESHELL_LOADED=1

: "${FORESHELL_HOME:=$HOME/.foreshell}"
: "${FORESHELL_SOCK:=$FORESHELL_HOME/foreshell.sock}"
: "${FORESHELL_BIN:=foreshell}"
: "${FORESHELL_HINT:=1}"

_fs_US=$'\x1f'
_fs_RS=$'\x1e'
_fs_sid="$$-${RANDOM}${RANDOM}"
export FORESHELL_TAB="$_fs_sid"
_fs_req=0
_fs_hist=""
_fs_pwd=$PWD
_fs_next=""
_fs_spawned=0
_fs_used=()
_fs_opts=()      # what → goes through
_fs_mode=""
_fs_last=""      # what → put on the line
_fs_typed=0      # characters typed before that
_fs_at=0

_fs_enc() { REPLY=${1//$'\n'/$_fs_RS}; REPLY=${REPLY//$_fs_US/ }; }

_fs_spawn() {
  local now; printf -v now '%(%s)T' -1 2>/dev/null || now=$SECONDS
  (( now - _fs_spawned < 30 )) && return
  _fs_spawned=$now
  ( "$FORESHELL_BIN" start --quiet </dev/null >/dev/null 2>&1 & ) 2>/dev/null
}

_fs_plain() { [[ ${1//$'\n'/} != *[[:cntrl:]]* ]]; }

# _fs_talk LINE... : send lines (the last one a one-shot 'p' request); sets _fs_out
_fs_talk() {
  _fs_out=""
  if [[ ! -S $FORESHELL_SOCK ]]; then _fs_spawn; return 1; fi
  local reply
  reply=$(printf '%s\n' "$@" | "$FORESHELL_BIN" talk "$FORESHELL_SOCK" 2>/dev/null) || { _fs_spawn; return 1; }
  [[ $reply == S$_fs_US* ]] || return 1
  reply=${reply#S$_fs_US*$_fs_US}$_fs_US         # suggestion, list mode, option...
  # A quoted part can have several lines. In 3.2 those would run it, so there they're left out.
  (( BASH_VERSINFO[0] >= 4 )) && reply=${reply//$_fs_RS/$'\n'}
  _fs_out=${reply%%$_fs_US*}; reply=${reply#*$_fs_US}
  _fs_mode=${reply%%$_fs_US*}; reply=${reply#*$_fs_US}
  _fs_opts=()
  while [[ -n $reply ]]; do
    _fs_plain "${reply%%$_fs_US*}" && _fs_opts+=("${reply%%$_fs_US*}")
    reply=${reply#*$_fs_US}
  done
  _fs_plain "$_fs_out" || _fs_out=""             # it is about to be printed or typed
  return 0
}

_fs_predict_line() {  # $1 = buffer -> prints nothing, sets _fs_out
  local b d
  _fs_enc "$1"; b=$REPLY
  _fs_enc "$PWD"; d=$REPLY
  _fs_req=$((_fs_req + 1))
  _fs_talk "p$_fs_US$_fs_sid$_fs_US$_fs_req$_fs_US$d$_fs_US$b"
}

_fs_prompt() {
  local ec=$? line num cmd msgs=()
  line=$(HISTTIMEFORMAT= builtin history 1)
  if [[ $line =~ ^[[:space:]]*([0-9]+)[*[:space:]]+(.*)$ ]]; then
    num=${BASH_REMATCH[1]}
    cmd=${BASH_REMATCH[2]}
  fi
  if [[ -n $_fs_hist && -n $num && $num != "$_fs_hist" && -n $cmd && $cmd != ' '* ]]; then
    local c d
    _fs_enc "$cmd"; c=$REPLY
    _fs_enc "$_fs_pwd"; d=$REPLY
    # Accepted suggestions first: they belong to the command being recorded.
    (( ${#_fs_used[@]} )) && msgs+=("${_fs_used[@]}")
    msgs+=("R$_fs_US$_fs_sid$_fs_US$ec$_fs_US""0$_fs_US$d$_fs_US$c")
  fi
  _fs_used=()
  _fs_hist=${num:-x}
  _fs_pwd=$PWD
  local b d
  _fs_enc "$PWD"; d=$REPLY
  _fs_req=$((_fs_req + 1))
  if (( BASH_VERSINFO[0] >= 4 )); then
    msgs+=("B$_fs_US$_fs_sid$_fs_US$d")  # prepare for → without ranking the empty line
  else
    msgs+=("p$_fs_US$_fs_sid$_fs_US$_fs_req$_fs_US$d$_fs_US")
  fi
  _fs_next=""
  _fs_last=""
  _fs_opts=()
  if _fs_talk "${msgs[@]}" && (( BASH_VERSINFO[0] < 4 )); then
    _fs_next=$_fs_out
    if [[ -n $_fs_next && $FORESHELL_HINT == 1 ]]; then
      printf '\033[2m  ↳ %s%s\033[0m\n' "$_fs_next" "   Ctrl-]"
      if [[ $_fs_mode == list ]]; then
        local o
        for o in "${_fs_opts[@]}"; do [[ $o == "$_fs_next" ]] || printf '\033[2m    %s\033[0m\n' "$o"; done
      fi
    fi
  fi
  if (( BASH_VERSINFO[0] < 4 )); then
    local m=${_fs_next//\\/\\\\}
    bind "\"\\C-]\": \"${m//\"/\\\"}\"" 2>/dev/null
  fi
  return $ec
}

if (( BASH_VERSINFO[0] >= 4 )); then
  _fs_put() {
    _fs_enc "$1"
    _fs_used+=("A$_fs_US$_fs_sid$_fs_US$_fs_typed$_fs_US$REPLY")
    READLINE_LINE=$1
    READLINE_POINT=${#1}
    _fs_last=$1
  }
  _fs_right() {
    if (( READLINE_POINT < ${#READLINE_LINE} )); then
      READLINE_POINT=$((READLINE_POINT + 1))
      return
    fi
    local s=""
    if [[ -n $_fs_last && $READLINE_LINE == "$_fs_last" ]] && (( ${#_fs_opts[@]} > 1 )); then
      if (( ++_fs_at < ${#_fs_opts[@]} )); then      # → again: the next option
        _fs_put "${_fs_opts[_fs_at]}"
      else                                           # after the last: what was typed
        READLINE_LINE=${READLINE_LINE:0:_fs_typed}
        READLINE_POINT=${#READLINE_LINE}
        _fs_last=""
      fi
      return
    fi
    _fs_typed=${#READLINE_LINE}
    if [[ -n $READLINE_LINE ]] && _fs_predict_line "$READLINE_LINE"; then
      s=$_fs_out
    fi
    if [[ -n $s && $s == "$READLINE_LINE"* ]]; then
      _fs_at=0
      _fs_put "$s"
    fi
  }
  if (( BASH_VERSINFO[0] > 4 || BASH_VERSINFO[1] >= 3 )); then
    bind -x '"\e[C": _fs_right'
    bind -x '"\eOC": _fs_right'
  else
    # Before 4.3, bind -x only works on single keys: send the arrow through Ctrl-].
    bind -x '"\C-]": _fs_right'
    bind '"\e[C": "\C-]"'
    bind '"\eOC": "\C-]"'
  fi
fi

if [[ ";${PROMPT_COMMAND:-};" != *";_fs_prompt;"* ]]; then
  PROMPT_COMMAND="_fs_prompt${PROMPT_COMMAND:+;$PROMPT_COMMAND}"
fi
