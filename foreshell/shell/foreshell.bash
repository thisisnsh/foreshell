# foreshell.bash: AI next-command suggestions for bash.
#
# Readline can't draw ghost text, so in bash foreshell:
#   * prints the predicted next command as a dim hint above the prompt
#     (only when it is confident), and
#   * →  at the end of the line fills in the prediction for what you've typed
#     (or the hinted command on an empty line). Pressing → again goes through the
#     other options. This needs bash >= 4.
#   * Ctrl-]  fills in the hinted command on bash 3.2 (macOS's /bin/bash), which
#     doesn't let plugins edit the line but can bind a key to fixed text.

[[ $- == *i* ]] || return 0
[[ -n ${_FORESHELL_LOADED:-} ]] && return 0
command -v nc >/dev/null 2>&1 || return 0
_FORESHELL_LOADED=1

: "${FORESHELL_HOME:=$HOME/.foreshell}"
: "${FORESHELL_SOCK:=$FORESHELL_HOME/foreshell.sock}"
: "${FORESHELL_BIN:=foreshell}"
: "${FORESHELL_HINT:=1}"

_fs_US=$'\x1f'
_fs_RS=$'\x1e'
_fs_sid="$$-${RANDOM}${RANDOM}"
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
_fs_hint_suffix=""
if (( BASH_VERSINFO[0] >= 4 )); then _fs_hint_suffix="   →"; else _fs_hint_suffix="   Ctrl-]"; fi

_fs_enc() { REPLY=${1//$'\n'/$_fs_RS}; REPLY=${REPLY//$_fs_US/ }; }

_fs_spawn() {
  local now; printf -v now '%(%s)T' -1 2>/dev/null || now=$SECONDS
  (( now - _fs_spawned < 30 )) && return
  _fs_spawned=$now
  ( "$FORESHELL_BIN" start --quiet </dev/null >/dev/null 2>&1 & ) 2>/dev/null
}

# _fs_talk LINE... : send lines (the last one a one-shot 'p' request); sets _fs_out
_fs_talk() {
  _fs_out=""
  if [[ ! -S $FORESHELL_SOCK ]]; then _fs_spawn; return 1; fi
  local reply
  reply=$(printf '%s\n' "$@" | nc -U "$FORESHELL_SOCK" 2>/dev/null) || { _fs_spawn; return 1; }
  [[ $reply == S$_fs_US* ]] || return 1
  reply=${reply#S$_fs_US*$_fs_US}$_fs_US         # suggestion, list mode, option...
  _fs_out=${reply%%$_fs_US*}; reply=${reply#*$_fs_US}
  _fs_mode=${reply%%$_fs_US*}; reply=${reply#*$_fs_US}
  _fs_opts=()
  while [[ -n $reply ]]; do
    [[ ${reply%%$_fs_US*} == *[[:cntrl:]]* ]] || _fs_opts+=("${reply%%$_fs_US*}")
    reply=${reply#*$_fs_US}
  done
  [[ $_fs_out == *[[:cntrl:]]* ]] && _fs_out=""  # it is about to be printed or typed
  return 0
}

_fs_predict_line() {  # $1 = buffer -> prints nothing, sets _fs_out (may wait for the LLM)
  local b d
  _fs_enc "$1"; b=$REPLY
  _fs_enc "$PWD"; d=$REPLY
  _fs_req=$((_fs_req + 1))
  _fs_talk "w$_fs_US$_fs_sid$_fs_US$_fs_req$_fs_US$d$_fs_US$b"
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
  msgs+=("p$_fs_US$_fs_sid$_fs_US$_fs_req$_fs_US$d$_fs_US")
  [[ -n ${TMUX:-} && -n ${TMUX_PANE:-} ]] && msgs=("T$_fs_US$_fs_sid$_fs_US${TMUX%%,*}$_fs_US$TMUX_PANE" "${msgs[@]}")
  _fs_next=""
  _fs_last=""
  _fs_opts=()
  if _fs_talk "${msgs[@]}"; then
    _fs_next=$_fs_out
    if [[ -n $_fs_next && $FORESHELL_HINT == 1 ]]; then
      printf '\033[2m  ↳ %s%s\033[0m\n' "$_fs_next" "$_fs_hint_suffix"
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
    if [[ -z $READLINE_LINE ]]; then
      s=$_fs_next
      [[ -z $s ]] && _fs_predict_line "" && s=$_fs_out
    elif _fs_predict_line "$READLINE_LINE"; then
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
