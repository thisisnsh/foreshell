# foreshell.zsh: suggestions for zsh while you type, shown as ghost text.
#
#   →  / Ctrl-F / End     accept the suggestion
#   ⌥→ / Alt-F            accept the next word
#   ↓ / ↑                 go through the other options
#   ←                     dismiss: no more suggestions until the line is cleared, or → or ↓
#                         (or Esc: foreshell settings dismiss esc)
#                         (↑ on the first option, or typing, closes just the list)
#
# Talks to the foreshell daemon over a Unix socket with zsh's built-in zsocket,
# fully async (zle -F), so typing never waits on the model.

[[ -o interactive ]] || return 0
(( ${+_FORESHELL_LOADED} )) && return 0
zmodload zsh/net/socket 2>/dev/null || return 0
zmodload zsh/datetime 2>/dev/null || return 0
zmodload zsh/terminfo 2>/dev/null
autoload -Uz add-zsh-hook add-zle-hook-widget || return 0
typeset -g _FORESHELL_LOADED=1

: ${FORESHELL_HOME:=$HOME/.foreshell}
: ${FORESHELL_SOCK:=$FORESHELL_HOME/foreshell.sock}
: ${FORESHELL_BIN:=foreshell}
: ${FORESHELL_HIGHLIGHT:=fg=8}
: ${FORESHELL_SELECTED:=fg=default}

typeset -g _fs_fd= _fs_watching= _fs_sugg= _fs_cmd= _fs_cwd= _fs_t0= _fs_last_buf=
typeset -g _fs_sid="$$-$EPOCHSECONDS-$RANDOM"
export FORESHELL_TAB="$_fs_sid"
typeset -gi _fs_req=0 _fs_spawned=0 _fs_sel=0 _fs_mark=0 _fs_mark_end=0 _fs_hide=0 _fs_off=0 _fs_flick=0 _fs_lit=-1 _fs_burning=0 _fs_rest=0 _fs_shown=0 _fs_wait=0 _fs_more=0
typeset -g _fs_mode= _fs_first= _fs_flicked=
typeset -g _fs_key=left _fs_flicker=off _fs_keymap=emacs _fs_held= _fs_was=
typeset -ga _fs_opts _fs_heat _fs_flame
typeset -g _fs_US=$'\x1f' _fs_RS=$'\x1e' _fs_NL=$'\n'

# zsh-autosuggestions draws into the same spot (POSTDISPLAY). foreshell already
# includes history-prefix matching, so switch it off unless asked not to.
if [[ -z $FORESHELL_KEEP_AUTOSUGGEST ]]; then
  typeset -g _ZSH_AUTOSUGGEST_DISABLED=1
  typeset -ga ZSH_AUTOSUGGEST_IGNORE_WIDGETS
  ZSH_AUTOSUGGEST_IGNORE_WIDGETS+=('foreshell-*' '_fs_*')
fi

# ---------------------------------------------------------------- transport
_fs_enc() { REPLY=${1//$'\n'/$_fs_RS}; REPLY=${REPLY//$_fs_US/ } }

_fs_spawn() {
  (( EPOCHSECONDS - _fs_spawned < 30 )) && return
  _fs_spawned=$EPOCHSECONDS
  ( "$FORESHELL_BIN" start --quiet </dev/null >/dev/null 2>&1 & ) 2>/dev/null
}

_fs_connect() {
  [[ -n $_fs_fd ]] && return 0
  if [[ -S $FORESHELL_SOCK ]] && zsocket $FORESHELL_SOCK 2>/dev/null; then
    _fs_fd=$REPLY
    _fs_send C || return 1
    return 0
  fi
  _fs_spawn
  return 1
}

_fs_disconnect() {
  [[ -n $_fs_fd ]] || return 0
  [[ -n $_fs_watching ]] && zle -F $_fs_fd 2>/dev/null
  exec {_fs_fd}>&- 2>/dev/null
  _fs_fd= _fs_watching= _fs_incoming=
}

_fs_send() {
  setopt localoptions localtraps
  trap '' PIPE
  print -rn -u $_fs_fd -- "$1"$'\n' 2>/dev/null && return 0
  _fs_disconnect
  return 1
}

# Only callable from widgets: route socket replies into the line editor.
_fs_watch() {
  [[ -n $_fs_fd && $_fs_watching != $_fs_fd ]] || return 0
  zle -F $_fs_fd _fs_on_reply 2>/dev/null && _fs_watching=$_fs_fd
}

# ------------------------------------------------------------ ghost text
_fs_valid() {
  (( ! _fs_off )) && [[ -n $BUFFER && -n $_fs_sugg && $_fs_sugg == "$BUFFER"* && $_fs_sugg != "$BUFFER" ]] && (( CURSOR == $#BUFFER ))
}

_fs_highlight() {
  region_highlight=( "${(@)region_highlight:#*memo=foreshell*}" )
  (( $#POSTDISPLAY )) || return 0                  # zle beeps when a widget returns non-zero
  local -i n=$(( $#BUFFER + $#POSTDISPLAY ))
  region_highlight+=( "$#BUFFER $n $FORESHELL_HIGHLIGHT,memo=foreshell" )
  if (( $#_fs_flame && ! _fs_sel )) && _fs_valid; then
    local -i i j end=$(( $#_fs_sugg - $#BUFFER ))
    (( end > $#_fs_flame )) && end=$#_fs_flame
    for (( i = 1; i <= end; i = j )); do           # one entry for neighbours of the same shade
      for (( j = i + 1; j <= end && _fs_flame[j] == _fs_flame[i]; j++ )) :
      region_highlight+=( "$(( $#BUFFER + i - 1 )) $(( $#BUFFER + j - 1 )) fg=$_fs_flame[i],memo=foreshell" )
    done
  fi
  (( _fs_mark_end )) && region_highlight+=(
    "$(( $#BUFFER + _fs_mark )) $(( $#BUFFER + _fs_mark_end )) ${FORESHELL_SELECTED},memo=foreshell" )
  return 0
}

# The ghost text, and under it the other options when the list is open.
_fs_render() {
  emulate -L zsh
  POSTDISPLAY= _fs_mark=0 _fs_mark_end=0
  local -i open=0 ghost=0
  if _fs_valid; then
    POSTDISPLAY=${_fs_sugg:$#BUFFER} ghost=1
    _fs_kindle
    if (( _fs_lit >= 0 )); then                    # spaces for the rest, so nothing moves
      local rest=${POSTDISPLAY:$_fs_lit}
      POSTDISPLAY=${POSTDISPLAY:0:$_fs_lit}${rest//[^$'\n']/ }
    fi
  fi
  if (( _fs_off )); then :
  elif (( _fs_sel )) || [[ $_fs_mode == list && $_fs_hide == 0 ]]; then
    if (( CURSOR == $#BUFFER )) && [[ $BUFFER != *$'\n'* ]]; then
      local o line
      local -i k=0 w=$(( COLUMNS - 5 ))
      local -a rows
      for o in "${_fs_opts[@]}"; do
        [[ $o == "$BUFFER"* && $o != "$BUFFER" ]] && rows+=("$o")
      done
      if (( $#rows > 1 || (_fs_sel && $#rows) )); then
        open=1
        local -i ROWS=5 total=$#rows top=1             # it scrolls to keep the chosen one in view
        (( _fs_sel > ROWS )) && top=$(( _fs_sel - ROWS + 1 ))
        rows=( "${(@)rows[top,top+ROWS-1]}" )
        for o in "${rows[@]}"; do
          line=${${o//$'\n'/ }[1,w]}
          if [[ $o == "$_fs_sugg" ]]; then
            _fs_mark=$(( $#POSTDISPLAY + 1 ))
            POSTDISPLAY+=$'\n'"  › $line"
            _fs_mark_end=$#POSTDISPLAY
          else
            POSTDISPLAY+=$'\n'"    $line"
          fi
        done
        (( _fs_sel && total > top + ROWS - 1 )) && POSTDISPLAY+=$'\n'"    ↓ $(( total - top - ROWS + 1 )) more"
      fi
    fi
  fi
  _fs_shown=$(( open || ghost ))
  _fs_hold_esc $open
  _fs_highlight
}

# Esc is only ours while there is something to dismiss. In vi mode it has a job already, so
# there one Esc is only taken while the list is open. Once dismissed, it stays ours for the
# rest of the line if it did nothing before: otherwise pressing it again would beep.
_fs_hold_esc() {  # $1 = the list is open
  local seq=
  [[ $_fs_key == esc ]] && { (( $1 )) || [[ $_fs_shown == 1 && $_fs_keymap == emacs ]] } && seq='^['
  [[ $_fs_off == 1 && $_fs_was == undefined-key ]] && seq=$_fs_held
  _fs_hold "$seq"
}

_fs_hold() {  # $1 = the keys to take, or nothing to give them back
  [[ $1 == "$_fs_held" ]] && return 0
  if [[ -n $_fs_held ]]; then
    if [[ $_fs_was == undefined-key ]]; then
      bindkey -M $_fs_keymap -r $_fs_held
    else
      bindkey -M $_fs_keymap $_fs_held $_fs_was
    fi
  fi
  _fs_held=$1 _fs_was=
  [[ -n $1 ]] || return 0
  _fs_was=${"$(bindkey -M $_fs_keymap $1)"##* }
  bindkey -M $_fs_keymap $1 foreshell-dismiss
  return 0
}

# Arrows and Alt start with an Esc too, so when Esc is ours zsh waits 0.4 seconds to see if
# more follows. Terminals send those at once, so 0.04 is enough. zsh looks at KEYTIMEOUT only
# when it starts reading a line: change it right before, and give it back right after.
_fs_quick_esc() {
  _fs_find_keymap
  [[ $_fs_key == esc && $_fs_keymap == emacs ]] && (( KEYTIMEOUT > 4 && ! _fs_wait )) || return 0
  _fs_wait=$KEYTIMEOUT KEYTIMEOUT=4
}
_fs_usual_esc() {
  (( _fs_wait )) && KEYTIMEOUT=$_fs_wait
  _fs_wait=0
}
_fs_find_keymap() {
  if [[ "$(bindkey -lL main)" == *viins* ]]; then _fs_keymap=viins; else _fs_keymap=emacs; fi
}

_fs_request() {
  (( _fs_off )) && return 0                          # dismissed
  (( PENDING || KEYS_QUEUED_COUNT )) && return 0     # mid-paste / typing fast
  (( ${+ISEARCHMATCH_ACTIVE} && ISEARCHMATCH_ACTIVE )) && return 0
  [[ $BUFFER == ' '* || $BUFFER == *$'\n'* ]] && return 0
  (( CURSOR == $#BUFFER )) || return 0
  _fs_connect || return 0
  _fs_watch
  (( ++_fs_req ))                                  # replies to what was there before are too late
  [[ -n $BUFFER ]] || return 0                       # nothing typed, nothing suggested
  local b d
  _fs_enc "$BUFFER"; b=$REPLY
  _fs_enc "$PWD"; d=$REPLY
  _fs_send "P$_fs_US$_fs_sid$_fs_US$_fs_req$_fs_US$d$_fs_US$b"
}

typeset -g _fs_incoming=
# Read a socket chunk in one call. Keep unfinished replies across callbacks
# and handle every complete line, including frames sent alongside suggestions.
zmodload zsh/system 2>/dev/null || true

_fs_on_reply() {
  emulate -L zsh
  local fd=$1 line
  if [[ -z $2 ]]; then
    if (( $+builtins[sysread] )); then
      if sysread -i $fd -s 8192 line; then
        _fs_incoming+=$line
        while [[ $_fs_incoming == *$_fs_NL* ]]; do
          line=${_fs_incoming%%$_fs_NL*}
          _fs_incoming=${_fs_incoming#*$_fs_NL}
          _fs_reply "$line"
        done
        return 0
      fi
    elif IFS= read -r -u $fd line; then
      _fs_reply "$line"
      return 0
    fi
  fi
  _fs_disconnect
  (( _fs_burning )) && _fs_call _fs_frame 0 0    # don't leave it half burnt
  return 0
}

_fs_reply() {
  local line=$1
  local -a f
  f=( "${(@ps:$_fs_US:)line}" )
  if [[ $f[1] == C ]]; then
    _fs_hold ''
    _fs_key=$f[2] _fs_flicker=${f[3]:-off}
  elif [[ $f[1] == F && $f[2] == $_fs_flick ]]; then
    _fs_call _fs_frame $f[4] $f[3]
  elif [[ $f[1] == S && $f[2] == $_fs_req ]]; then
    _fs_call _fs_apply "${(@)f}"
  fi
  return 0
}

# A reply isn't a key press. Without nolast, $LASTWIDGET would say it was, and
# oh-my-zsh's ↑ would start its search over each time instead of going further back.
_fs_call() { zle $1 -f nolast -- "${(@)@[2,-1]}" 2>/dev/null || zle $1 -- "${(@)@[2,-1]}" }

_fs_apply() {
  emulate -L zsh
  local -a f
  f=( "$@" )
  f=( "${(@)f//$_fs_RS/$_fs_NL}" )                 # a quoted part can have several lines
  _fs_valid && [[ $f[3] != "$BUFFER"* ]] && return 0   # someone is typing along what's there
  _fs_opts=( "${(@)f[5,-1]}" )
  if (( _fs_more )) && _fs_valid; then             # only the list was asked for
    _fs_opts=( "$_fs_sugg" "${(@)_fs_opts:#${(b)_fs_sugg}}" )
  else
    _fs_sugg=$f[3]
  fi
  _fs_more=0 _fs_mode=$f[4]
  _fs_render
  zle -R
  return 0
}

# The daemon keeps the time, so the flame needs no processes: it says when to draw, and we
# ask for the next frame for as long as the suggestion is there. In the first LIGHTING
# steps the characters appear one after another, or a few at a time in long ones.
_fs_kindle() {  # there is grey text: light it, or keep it burning
  local -i step=16 LIGHTING=16
  (( _fs_sel )) && { _fs_lit=-1; return 0 }
  if [[ $_fs_flicked != "$_fs_sugg" ]]; then       # not again when it stays the same
    _fs_flicked=$_fs_sugg _fs_flame=() _fs_heat=() _fs_rest=0 _fs_burning=0 _fs_lit=-1
    (( ++_fs_flick ))
    [[ $_fs_flicker != off ]] && _fs_lit=$(( ($#_fs_sugg - $#BUFFER) / LIGHTING + 1 )) step=0
  fi
  if [[ $_fs_flicker == off || $KEYS == $'\e' ]] || (( ${terminfo[colors]:-0} < 256 )); then
    _fs_lit=-1
  elif (( ! _fs_burning && ! _fs_rest )); then
    if _fs_send "F$_fs_US$_fs_flick$_fs_US$step"; then _fs_burning=1; else _fs_lit=-1; fi
  fi
  return 0
}

_fs_frame() {  # $1 = strength, 0 to 100, $2 = step
  emulate -L zsh
  local -i n=$(( $#_fs_sugg - $#BUFFER )) step=$2 LIGHTING=16
  _fs_flame=() _fs_burning=0
  # Half a key, like the Esc of vi mode: each frame would restart zsh's wait for the rest.
  if (( $1 && ! _fs_sel )) && [[ $KEYS != $'\e' ]] && _fs_valid; then
    (( _fs_lit >= 0 && (_fs_lit += n / LIGHTING + 1) >= n )) && _fs_lit=-1
    (( _fs_lit < 0 && step < LIGHTING )) && step=LIGHTING
    _fs_burn $1 $(( _fs_lit < 0 ? n : _fs_lit ))
    _fs_send "F$_fs_US$_fs_flick$_fs_US$step" && _fs_burning=1
  fi
  (( _fs_burning )) || _fs_flame=() _fs_lit=-1
  (( $1 )) || _fs_rest=1
  _fs_render
  zle -R
  return 0
}

# Each character has its own heat, which wanders and spreads to the ones beside it. The
# shades stay around the middle of the 24 greys, to be readable on dark and light.
_fs_burn() {  # $1 = strength, $2 = characters
  local -i i n=$(( $2 < 300 ? $2 : 300 )) h new=$(( _fs_lit < 0 ? 50 : 100 ))    # the tip is the hottest
  local -a old
  old=( $_fs_heat )
  _fs_heat=()
  for (( i = 1; i <= n; i++ )); do
    h=$(( (${old[i-1]:-50} + 2 * ${old[i]:-$new} + ${old[i+1]:-$new}) / 4 + RANDOM % 71 - 35 ))
    (( h = h < 0 ? 0 : h > 100 ? 100 : h ))
    _fs_heat+=( $h )
    _fs_flame+=( $(( 244 + (h - 50) * 7 * $1 / 5000 )) )
  done
}

# ---------------------------------------------------------------- zle hooks
_fs_line_init() {
  _fs_hold ''
  _fs_usual_esc
  _fs_sugg= _fs_opts=() _fs_sel=0 _fs_hide=0 _fs_off=0 _fs_flame=() _fs_burning=0 _fs_flicked= _fs_last_buf=$BUFFER
  (( ++_fs_flick ))
  _fs_request
  if [[ -n $_fs_fd && -z $BUFFER ]]; then
    _fs_enc "$PWD"
    _fs_send "W$_fs_US$_fs_sid$_fs_US$REPLY"
  fi
}

_fs_pre_redraw() {
  emulate -L zsh
  if [[ "$BUFFER" != "$_fs_last_buf" ]]; then
    local -i typed=$(( $#BUFFER - $#_fs_last_buf ))
    if (( typed > 0 )); then                       # the flame stays with its characters
      _fs_flame[1,typed]=() _fs_heat[1,typed]=()
      (( _fs_lit >= 0 )) && _fs_lit=$(( _fs_lit > typed ? _fs_lit - typed : 0 ))
    fi
    _fs_rest=0
    _fs_last_buf=$BUFFER
    _fs_sel=0 _fs_hide=0
    [[ -z $BUFFER ]] && _fs_off=0 _fs_sugg=         # cleared: start afresh
    _fs_more=0
    if ! _fs_valid || [[ $BUFFER == *[[:space:]] ]]; then
      _fs_sugg= _fs_flicked= _fs_opts=()
      _fs_request
    elif (( typed < 0 || $#_fs_opts >= 20 )); then # typing along the ghost text keeps it, but
      local -i before=$_fs_req                     # others may fit now that weren't in the list
      _fs_request
      _fs_more=$(( _fs_req != before ))
    fi
  fi
  (( _fs_shown || $#_fs_sugg || _fs_sel || $#_fs_held )) && _fs_render
  return 0
}

_fs_line_finish() {
  (( ++_fs_req ))                                  # drop replies still in flight
  _fs_sugg= _fs_opts=() _fs_sel=0 _fs_off=0 _fs_mark_end=0 POSTDISPLAY=
  _fs_hold ''
  _fs_highlight
  zle -R
}

# Tell the daemon a suggestion was used, so `foreshell stats` can count it.
_fs_accepted() {  # $1 = characters typed so far, $2 = text now on the line
  [[ -n $_fs_fd ]] || return 0
  _fs_enc "$2"
  _fs_send "A$_fs_US$_fs_sid$_fs_US$1$_fs_US$REPLY"
}

# ------------------------------------------------------------------ widgets
_fs_accept_with() {
  if _fs_valid; then
    _fs_accepted $#BUFFER "$_fs_sugg"
    BUFFER=$_fs_sugg CURSOR=${#_fs_sugg} _fs_last_buf=$_fs_sugg _fs_sugg= _fs_opts=() _fs_sel=0
    [[ $BUFFER == */ || $BUFFER == *[[:space:]] ]] && _fs_request               # a folder: go on with what's in it
    _fs_render
  else
    zle $1
  fi
}
foreshell-accept() {
  if (( _fs_off && CURSOR == $#BUFFER )); then _fs_bring_back; else _fs_accept_with .forward-char; fi
}
foreshell-accept-eol() { _fs_accept_with .end-of-line }
foreshell-accept-word() {
  emulate -L zsh
  if _fs_valid; then
    local rest=${_fs_sugg:$#BUFFER}
    [[ $rest =~ '^[[:space:]]*[^[:space:]/]*/?' ]] && rest=$MATCH
    _fs_accepted $#BUFFER "$BUFFER$rest"
    BUFFER+=$rest CURSOR=$#BUFFER _fs_last_buf=$BUFFER
    [[ $BUFFER == */ || $BUFFER == *[[:space:]] ]] && _fs_request
    _fs_render
  else
    zle .forward-word
  fi
}

# ↓ on the line being typed does nothing in zsh, so it can open the list. When moving
# through history or a multi-line command, both keys do what they always did.
_fs_pick() {
  local -a rows
  local o
  for o in "${_fs_opts[@]}"; do [[ $o == "$BUFFER"* && $o != "$BUFFER" ]] && rows+=("$o"); done
  (( $#rows )) || return 1
  if (( ! _fs_sel )); then
    _fs_first=$_fs_sugg _fs_hide=0
    if _fs_valid; then (( $#rows > 1 )) || return 1; _fs_sel=2; else _fs_sel=1; fi
  else
    (( _fs_sel = (_fs_sel - 1 + $1 + $#rows) % $#rows + 1 ))
  fi
  (( ++_fs_req ))                                  # a late AI answer must not move the list
  _fs_sugg=$rows[_fs_sel]
  _fs_render
}
_fs_close() {
  (( _fs_sel )) && _fs_sugg=$_fs_first             # back to how it was before ↓
  _fs_sel=0 _fs_hide=1
  (( ++_fs_req ))
  _fs_render
}
_fs_bring_back() {  # after it was dismissed
  emulate -L zsh
  _fs_off=0 _fs_flicked=
  _fs_valid || _fs_request
  _fs_render
}
foreshell-dismiss() {
  emulate -L zsh
  if (( _fs_shown && ! _fs_off )) && [[ -n $_fs_fd ]]; then   # for `foreshell stats`
    _fs_enc "${_fs_sugg:-$_fs_opts[1]}"
    _fs_send "D$_fs_US$_fs_sid$_fs_US$REPLY"
  fi
  _fs_off=1
  _fs_close
}
foreshell-left() {
  emulate -L zsh
  if [[ $_fs_key == left ]] && (( _fs_shown && CURSOR == $#BUFFER )); then
    zle foreshell-dismiss
  else
    zle .backward-char
  fi
}
foreshell-down() {
  emulate -L zsh
  if (( HISTNO == HISTCMD )) && [[ $BUFFER != *$'\n'* ]]; then
    if (( CURSOR == $#BUFFER )); then
      if (( _fs_off )); then _fs_bring_back; return 0; fi
      _fs_pick 1 && return 0
    fi
    # There is no line below, so zsh's own widgets would only beep. Others, like
    # history-substring-search, can be in the middle of a search here.
    [[ $WIDGET == down-line-or-* ]] && return 0
  fi
  zle _fs_orig_$WIDGET
}
foreshell-up() {
  emulate -L zsh
  if (( _fs_sel == 1 )); then _fs_close; return 0; fi
  if (( _fs_sel )) && _fs_pick -1; then return 0; fi
  zle _fs_orig_$WIDGET
}

# ------------------------------------------------------------- shell hooks
_fs_preexec() { _fs_cmd=${1:-$3} _fs_cwd=$PWD _fs_t0=$EPOCHREALTIME }

_fs_precmd() {
  local ec=$?
  _fs_hold ''
  _fs_quick_esc
  [[ -n $_fs_cmd ]] || return 0
  local cmd=$_fs_cmd
  _fs_cmd=
  [[ $cmd == ' '* ]] && return 0                  # leading space: never learned
  _fs_connect || return 0
  local dur=$(( (EPOCHREALTIME - _fs_t0) * 1000 )) c d
  _fs_enc "$cmd"; c=$REPLY
  _fs_enc "$_fs_cwd"; d=$REPLY
  _fs_send "R$_fs_US$_fs_sid$_fs_US$ec$_fs_US${dur%.*}$_fs_US$d$_fs_US$c"
}

zle -N _fs_apply
zle -N _fs_frame
zle -N foreshell-accept
zle -N foreshell-accept-eol
zle -N foreshell-accept-word
zle -N foreshell-dismiss
zle -N foreshell-left
add-zle-hook-widget line-init _fs_line_init
add-zle-hook-widget line-pre-redraw _fs_pre_redraw
add-zle-hook-widget line-finish _fs_line_finish
add-zsh-hook preexec _fs_preexec
precmd_functions=(_fs_precmd ${precmd_functions:#_fs_precmd})  # first, to see $?

() {
  local km w
  # Step in front of whatever the arrows run, under its own name: oh-my-zsh's history
  # search compares $LASTWIDGET with that name to know it is still searching.
  local key to
  for km in emacs viins; do
    for key to in '^[[B' down '^[OB' down '^[[A' up '^[OA' up; do
      w=${"$(bindkey -M $km $key)"##* }
      [[ $w == undefined-key ]] && { w=$to-line-or-history; bindkey -M $km $key $w }
      (( ${+widgets[_fs_orig_$w]} )) && continue
      zle -A $w _fs_orig_$w && zle -N $w foreshell-$to
    done
  done
  for km in emacs viins; do
    bindkey -M $km '^[[C' foreshell-accept '^[OC' foreshell-accept
    bindkey -M $km '^[[D' foreshell-left '^[OD' foreshell-left
    bindkey -M $km '^[[1;3C' foreshell-accept-word '^[[1;9C' foreshell-accept-word
  done
  bindkey -M emacs '^F' foreshell-accept '^E' foreshell-accept-eol \
    '^[[F' foreshell-accept-eol '^[OF' foreshell-accept-eol '^[f' foreshell-accept-word
}
