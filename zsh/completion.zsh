# zsh-pulse completion, autosuggestions, and pager adapter.
#
# Provides:
# 1. Hybrid Completer Integration:
#    - Preserves 100% of native Zsh completers (_complete: git, cargo, docker, nix, flags, subcommands).
#    - Intercepts paths with zsh-pulse's bounded Rust scanner to eliminate large directory hangs (/nix/store).
# 2. Category Grouping & Columnated Pager:
#    - Clean headings ([directories], [files], [commands], [history], [options]).
#    - Arrow-key menu selection via zsh/complist.
# 3. Arrow-Key Menu Navigation (Fish & zsh-autocomplete parity):
#    - Down-Arrow (↓ / Ctrl-N): Enters active completion menu immediately.
#    - Up-Arrow (↑ / Ctrl-P): Opens interactive multi-line history search menu.
# 4. Fish-Style Autosuggestions ($POSTDISPLAY):
#    - Full line acceptance: Right-Arrow (→), End, Ctrl-F, Ctrl-E.
#    - Word-by-word acceptance: Alt-Right, Alt-F, Ctrl-Right.
# 5. Tab & Shift-Tab:
#    - Tab: Expands or enters completion menu.
#    - Shift-Tab: Cycles backwards (reverse-menu-complete).
# 6. Recent Directories:
#    - Tracks visited directories for fast jump completions.

# Silence completion beeps and prevent typeahead confirmation prompts.
unsetopt list_beep 2>/dev/null
LISTMAX=1000
zstyle ':completion:*' list-prompt ''

# If the completion/history builtin was not compiled into the module, exit cleanly.
if (( ! $+builtins[zsh-pulse-complete] )); then
  return 0
fi

# Exit if both completion and history features are disabled by configuration.
if [[ ${ZSH_PULSE_COMPLETION:-1} == (0|[fF][aA][lL][sS][eE]|[oO][fF][fF]|[nN][oO]) && \
      ${ZSH_PULSE_HISTORY:-1} == (0|[fF][aA][lL][sS][eE]|[oO][fF][fF]|[nN][oO]) ]]; then
  return 0
fi

local has_autocomplete=0
local has_history=0
local has_autosuggest=0

if [[ ${ZSH_PULSE_COMPLETION:-1} != (0|[fF][aA][lL][sS][eE]|[oO][fF][fF]|[nN][oO]) ]]; then
  if zsh-pulse-complete --has-feature=autocomplete 2>/dev/null; then
    has_autocomplete=1
  fi
fi

if [[ ${ZSH_PULSE_HISTORY:-1} != (0|[fF][aA][lL][sS][eE]|[oO][fF][fF]|[nN][oO]) ]]; then
  if zsh-pulse-complete --has-feature=history 2>/dev/null; then
    has_history=1
  fi
fi

if [[ ${ZSH_PULSE_AUTOSUGGEST:-1} != (0|[fF][aA][lL][sS][eE]|[oO][fF][fF]|[nN][oO]) ]]; then
  has_autosuggest=1
fi

# Load menu selection module if either autocomplete or history is active.
if (( has_autocomplete || has_history )); then
  zmodload zsh/complist 2>/dev/null
fi

if (( has_autocomplete )); then
  # Configure completion menu styling and group headings.
  zstyle ':completion:*' menu select
  zstyle ':completion:*' group-name ''
  zstyle ':completion:*:descriptions' format '%B%F{yellow}[%d]%f%b'
  zstyle ':completion:*:messages' format '%F{red}%d%f'
  zstyle ':completion:*:warnings' format '%F{red}No matches for: %d%f'

  # Typeahead list-choices configuration:
  # Strictly prevent menu selection, text insertion, warning banners, and
  # outbound remote/SSH probing (e.g. `git clone git@github.com:...`, `scp`,
  # `rsync`) during live previews. Tab uses its own context and is unaffected.
  zstyle ':completion:list-choices:*' menu no
  zstyle ':completion:list-choices:*' warnings format ''
  zstyle ':completion:list-choices:*' messages format ''
  zstyle ':completion:list-choices:*' remote-access no
  zstyle ':completion:list-choices:*:files' remote-access no
fi

if (( has_autocomplete )); then
  typeset -gi _ZSH_PULSE_MAX_LINES=16
  typeset -gi _ZSH_PULSE_PARTIAL_LIST=0
  typeset -gi _ZSH_PULSE_TYPEAHEAD_VISIBLE=0

  # -------------------------------------------------------------------------
  # Asynchronous native-compsys preview (zpty + zle -F)
  #
  # The preview runs Zsh's native completion system (`_main_complete`) so
  # candidates, tags, headings, and colors match Tab. Native completers are
  # arbitrary shell code that may shell out to slow tools (e.g. `nix run .#`
  # evaluating a whole flake, or `git clone git@github.com:...` invoking
  # `ssh`). Running that synchronously on the ZLE thread freezes typing and
  # ignores ^C.
  #
  # When `zsh/zpty` and `zsh/system` are available (and
  # `ZSH_PULSE_TYPEAHEAD_ASYNC` is not 0), a single persistent worker is
  # forked lazily on the first preview request:
  #   - Zero startup cost and no fork per keystroke in steady state.
  #   - Sliding debounce (default 50 ms) runs inside the worker via `read -t`.
  #   - Watchdog timeout (default 3000 ms) kills runaway worker jobs.
  #   - Pre-truncated `compadd` calls are serialized as NUL-delimited data
  #     (never `eval`/`source`) and replayed in a fast `list-choices` widget,
  #     preserving native colors, group headings, `(MORE)`, and Down-Arrow
  #     menu selection.
  #   - `ZSH_PULSE_TYPEAHEAD_SKIP_COMMANDS` defaults to empty so `nix` and
  #     all other completers work out of the box.
  #   - Tab completion is always untouched (synchronous, full uncapped list).
  #
  # When `zsh/zpty` or `zsh/system` is unavailable (or async is disabled),
  # the widget falls back to the synchronous path with `remote-access no`,
  # optional opt-in skip list, and wall-clock budget cooldown.
  typeset -gi _ZSH_PULSE_TYPEAHEAD_ASYNC=${ZSH_PULSE_TYPEAHEAD_ASYNC:-1}
  typeset -gi _ZSH_PULSE_TYPEAHEAD_DEBOUNCE_MS=${ZSH_PULSE_TYPEAHEAD_DEBOUNCE_MS:-50}
  typeset -gi _ZSH_PULSE_TYPEAHEAD_TIMEOUT_MS=${ZSH_PULSE_TYPEAHEAD_TIMEOUT_MS:-3000}

  if (( $+ZSH_PULSE_TYPEAHEAD_SKIP_COMMANDS )); then
    typeset -ga _ZSH_PULSE_TYPEAHEAD_SKIP_COMMANDS=( ${(z)ZSH_PULSE_TYPEAHEAD_SKIP_COMMANDS} )
  else
    typeset -ga _ZSH_PULSE_TYPEAHEAD_SKIP_COMMANDS=()
  fi
  typeset -gi _ZSH_PULSE_TYPEAHEAD_BUDGET_MS=${ZSH_PULSE_TYPEAHEAD_BUDGET_MS:-250}
  typeset -gi _ZSH_PULSE_TYPEAHEAD_SLOW_COOLDOWN=${ZSH_PULSE_TYPEAHEAD_SLOW_COOLDOWN:-30}
  typeset -gA _ZSH_PULSE_TYPEAHEAD_SLOW=()

  # Timing needs zsh/datetime (used by the synchronous fallback budget).
  if zmodload zsh/datetime 2>/dev/null; then
    typeset -gi _ZSH_PULSE_PREVIEW_TIMED=1
  else
    typeset -gi _ZSH_PULSE_PREVIEW_TIMED=0
  fi

  # Async capability check: requires both zsh/zpty and zsh/system.
  typeset -gi _ZSH_PULSE_TA_HAS_ASYNC=0
  typeset -gi _ZSH_PULSE_TA_HAS_ZF=0
  if (( _ZSH_PULSE_TYPEAHEAD_ASYNC )); then
    if zmodload zsh/zpty 2>/dev/null && zmodload zsh/system 2>/dev/null; then
      _ZSH_PULSE_TA_HAS_ASYNC=1
      zmodload zsh/zselect 2>/dev/null || true
      # Load builtin file ops (zf_mv, zf_rm, zf_mkdir) to eliminate forks on keystrokes.
      if zmodload -F zsh/files b:zf_mv b:zf_rm b:zf_mkdir 2>/dev/null; then
        _ZSH_PULSE_TA_HAS_ZF=1
      fi
    fi
  fi

  # Async worker state.
  typeset -g _ZSH_PULSE_TA_DIR=""
  typeset -gi _ZSH_PULSE_TA_USE_IPC=0
  typeset -gi _ZSH_PULSE_TA_REPLY_FD=-1
  typeset -ga _ZSH_PULSE_TA_IPC_FDS=()
  typeset -g _ZSH_PULSE_TA_PTY="zsh-pulse-ta-$$"
  typeset -gi _ZSH_PULSE_TA_FD=-1
  typeset -gi _ZSH_PULSE_TA_PID=0
  typeset -g _ZSH_PULSE_TA_STATE="idle"   # idle | pending | running
  typeset -gi _ZSH_PULSE_TA_GEN=0
  typeset -g _ZSH_PULSE_TA_REQ_FILE=""
  typeset -g _ZSH_PULSE_TA_REPLY_FILE=""
  typeset -g _ZSH_PULSE_TA_REQ_BUFFER=""
  typeset -g _ZSH_PULSE_TA_READ_BUF=""
  typeset -gi _ZSH_PULSE_TA_CAPTURING=0
  typeset -gi _ZSH_PULSE_TA_BASE_SUBSHELL=0
  typeset -g _ZSH_PULSE_TA_OUT=""
  typeset -gi _ZSH_PULSE_TA_APPLY_PARTIAL=0

  # How many lines the typeahead preview may occupy.
  #
  # zsh-autocomplete's real-time listing is capped by *rendered lines*, not
  # by candidate count. Its default is 16 lines, further limited by the
  # terminal height and the space the current buffer already occupies:
  #
  #     min(16, LINES - BUFFERLINES - 1)
  #
  # Heading lines and the `(MORE)` marker count toward that cap. The
  # optional arguments exist so the formula can be tested without a
  # terminal; the widget calls this with no arguments.
  _zsh_pulse_typeahead_max_lines() {
    local -i max_lines=${ZSH_PULSE_TYPEAHEAD_LINES:-16}
    local -i lines=${1:-${LINES:-24}}
    local -i buffer_lines=${2:-${BUFFERLINES:-1}}

    _ZSH_PULSE_MAX_LINES=$(( lines - buffer_lines - 1 ))
    (( _ZSH_PULSE_MAX_LINES > max_lines )) && _ZSH_PULSE_MAX_LINES=$max_lines
    (( _ZSH_PULSE_MAX_LINES > 0 ))
  }

  # Number of leading arguments of a `compadd` call that are options.
  #
  # Adapted from zsh-autocomplete's `_autocomplete__compadd_opts_len`
  # (MIT; see ATTRIBUTION.md). The wrapper needs it to pass the original
  # option arguments through to the real builtin while replacing the
  # match list with the truncated one.
  _zsh_pulse_compadd_opts_len() {
    local -i len=$(( ${@[(i)(-|--)]} - 1 ))
    (( len < $# )) && return len

    len=${@[(I)-*]}
    [[ $@[len] == -*[PSpsiIdJVXxrRWFMOAD] ]] && (( len++ ))
    return len
  }

  # `_describe` adds a heading line for each group. The wrapper has to
  # reserve room for it before counting the candidates.
  _zsh_pulse_typeahead_describe() {
    local -i _ZSH_PULSE_DESCRIBED_LINES=1
    _zsh_pulse_typeahead_describe_old "$@"
  }

  # Stop the completion system from trying further tags once the preview
  # is full. `comptags` is shadowed only for the duration of the call and
  # restored by the widget's `always` block.
  _zsh_pulse_typeahead_compadd_disable() {
    _ZSH_PULSE_PARTIAL_LIST=1
    comptags() { false }
  }

  # Record a single effective `compadd` call as a NUL-delimited data record
  # inside the async worker. Probe calls (`-O`/`-D`/`-A`) and calls inside
  # `$(...)` measurement subshells are skipped. Array-backed options (`-d`,
  # `-ld`, `-a`, `-k`) are expanded inline so the parent replays pure data
  # with zero `eval`/`source`.
  _zsh_pulse_ta_record_compadd() {
    (( _ZSH_PULSE_TA_CAPTURING && ZSH_SUBSHELL == _ZSH_PULSE_TA_BASE_SUBSHELL )) || return 0
    if (( ! _ZSH_PULSE_TA_USE_IPC )) && [[ -z $_ZSH_PULSE_TA_OUT ]]; then
      return 0
    fi

    local -a rec_opts=() disp_vals=() match_vals=()
    local disp_flag=""
    local -i use_array=0 use_keys=0 is_probe=0 i=1 argc=$#
    local arg next

    while (( i <= argc )); do
      arg=$argv[i]
      if [[ $arg == "--" || $arg == "-" ]]; then
        (( i++ ))
        break
      fi
      if [[ $arg != -* || $arg == - ]]; then
        break
      fi
      case $arg in
        -a) use_array=1; (( i++ )); continue ;;
        -k) use_keys=1; (( i++ )); continue ;;
        -O|-D|-A) is_probe=1; break ;;
        -O*|-D*|-A*) is_probe=1; break ;;
        -d|-ld)
          if (( i < argc )); then
            next=$argv[i+1]
            disp_flag=$arg
            disp_vals=( "${(@PA)next}" )
            (( i += 2 ))
            continue
          fi
          ;;
        -ld*)
          next=${arg#-ld}
          disp_flag="-ld"
          disp_vals=( "${(@PA)next}" )
          (( i++ ))
          continue
          ;;
        -d*)
          next=${arg#-d}
          disp_flag="-d"
          disp_vals=( "${(@PA)next}" )
          (( i++ ))
          continue
          ;;
        -[PSpsiIdJVXxrRWFME])
          rec_opts+=( "$arg" )
          if (( i < argc )); then
            rec_opts+=( "$argv[i+1]" )
            (( i += 2 ))
          else
            (( i++ ))
          fi
          continue
          ;;
        *)
          rec_opts+=( "$arg" )
          (( i++ ))
          continue
          ;;
      esac
      (( i++ ))
    done

    (( is_probe )) && return 0

    if (( i <= argc )); then
      if (( use_array )); then
        local name
        for name in "${argv[i,argc]}"; do
          match_vals+=( "${(@PA)name}" )
        done
      elif (( use_keys )); then
        local name
        for name in "${argv[i,argc]}"; do
          match_vals+=( "${(@PAk)name}" )
        done
      else
        match_vals=( "${argv[i,argc]}" )
      fi
    fi

    # Write: REC \0 n_opts \0 opts... \0 disp_flag \0 n_disp \0 disp... \0 n_matches \0 matches... \0
    if (( _ZSH_PULSE_TA_USE_IPC )); then
      {
        print -rn -- $'REC\0'"${#rec_opts}"$'\0'
        (( ${#rec_opts} > 0 )) && printf '%s\0' "${rec_opts[@]}"
        print -rn -- "${disp_flag}"$'\0'"${#disp_vals}"$'\0'
        (( ${#disp_vals} > 0 )) && printf '%s\0' "${disp_vals[@]}"
        print -rn -- "${#match_vals}"$'\0'
        (( ${#match_vals} > 0 )) && printf '%s\0' "${match_vals[@]}"
      } >&$_ZSH_PULSE_TA_REPLY_FD
    else
      {
        {
          print -rn -- $'REC\0'"${#rec_opts}"$'\0'
          (( ${#rec_opts} > 0 )) && printf '%s\0' "${rec_opts[@]}"
          print -rn -- "${disp_flag}"$'\0'"${#disp_vals}"$'\0'
          (( ${#disp_vals} > 0 )) && printf '%s\0' "${disp_vals[@]}"
          print -rn -- "${#match_vals}"$'\0'
          (( ${#match_vals} > 0 )) && printf '%s\0' "${match_vals[@]}"
        } >> "$_ZSH_PULSE_TA_OUT"
      } 2>/dev/null
    fi
  }

  # `compadd` wrapper that keeps the preview within the line cap.
  #
  # Adapted from zsh-autocomplete's `.autocomplete:async:compadd`
  # (MIT; see ATTRIBUTION.md). The algorithm is the same: measure how
  # many lines a group would add, trim the match and display arrays when
  # they do not fit, and leave a `(MORE)` marker for the widget to append.
  _zsh_pulse_typeahead_compadd() {
    setopt localoptions multibyte

    local -A _opts_=()
    local -a _xopts_=() _displ_=() _matches_=()
    local _displ_name_= _matches_name_=

    zparseopts -A _opts_ -E -- D: E: O:

    local -i _unused_lines_=$(( _ZSH_PULSE_MAX_LINES - compstate[list_lines] ))

    # If `_grp` is not set, `_describe` is adding completions in a normal
    # way and the group bookkeeping below does not apply.
    if [[ -v _ZSH_PULSE_DESCRIBED_LINES && -n $_grp ]]; then
      # We cannot interfere while `_describe` is actually adding the
      # completions, or the layout breaks.
      if [[ -z $_opts_[-D] ]]; then
        builtin compadd "$@"
        local -i _ret_=$?
        _zsh_pulse_ta_record_compadd "$@"
        return _ret_
      fi

      _displ_name_=$_opts_[-D]
      _matches_name_=$_opts_[-O]

      # The preview is already full: tell `_describe` there is nothing
      # left to add for this group.
      if (( _ZSH_PULSE_PARTIAL_LIST )); then
        set -A $_displ_name_
        [[ -n $_matches_name_ ]] && set -A $_matches_name_
      fi

      builtin compadd "$@"
      local -i _ret_=$?

      local -i _ndisplay_=${(PA)#_displ_name_}
      local -i _lines_left_for_describe_=$(( _unused_lines_ - _ZSH_PULSE_DESCRIBED_LINES ))

      # The number of lines a `_describe` group adds is the number of
      # unique display strings.
      if (( ${#${(u)${(PA)_displ_name_}[@]#*:}} > _lines_left_for_describe_ )); then
        local -i _matches_to_remove=$_ndisplay_
        (( _lines_left_for_describe_ > 0 )) &&
            _matches_to_remove=$(( _ndisplay_ - _lines_left_for_describe_ ))
        if (( _matches_to_remove < _ndisplay_ )); then
          shift -p $_matches_to_remove $_displ_name_ $_matches_name_
        else
          set -A $_displ_name_
          [[ -n $_matches_name_ ]] && set -A $_matches_name_
        fi
        _ndisplay_=${(PA)#_displ_name_}
        _zsh_pulse_typeahead_compadd_disable
      fi
      (( _ZSH_PULSE_DESCRIBED_LINES += _ndisplay_ ))

      return _ret_
    fi

    # The preview is already full: drop this group's matches.
    if (( _ZSH_PULSE_PARTIAL_LIST )); then
      [[ -n $_opts_[-D] ]] && set -A $_opts_[-D]
      [[ -n $_opts_[-O] ]] && set -A $_opts_[-O]
      return 1
    fi

    if [[ -n $_opts_[-D]$_opts_[-O] ]]; then
      builtin compadd "$@"
      return
    fi

    # Zero-fork line-count estimate via `compadd -O` (never spawns `$(...)` subshells).
    # Extract `-X`/`-x` heading options and `-d`/`-ld` display option without adding matches.
    zparseopts -a _xopts_ -D -E -- X+: x+:
    local -i _new_heading_lines_=0
    if (( $#_xopts_ )); then
      local original="$_xopts_[2]"
      local formatted="${(%g:ce:)original}"
      local ansi_start=${(M)formatted##($'\C-[['[;[:digit:]]#m)#}
      local ansi_end=${(M)formatted%%($'\C-[['[;[:digit:]]#m)#}
      local text=${${formatted#$ansi_start}%$ansi_end}
      _xopts_=(
        "$_xopts_[1]"
        "${(mr:COLUMNS-1:)text%%[[:space:]]#}"
      )
      _xopts_[2]="${original/$text/$_xopts_[-1]}"
      _new_heading_lines_=1
    fi

    local -a _dopt_=()
    zparseopts -a _dopt_ -D -E -- d: ld:
    _displ_name_=$_dopt_[2]

    local -a _Dopt_=() _tmp_displ_=()
    if [[ -n $_displ_name_ ]]; then
      _tmp_displ_=( "${(@PA)_displ_name_}" )
      _Dopt_=( -D _tmp_displ_ )
    fi
    builtin compadd -O _matches_ $_Dopt_ "$@"
    local -i _nmatches_=$#_matches_

    if (( _nmatches_ == 0 )); then
      return 1
    fi

    # Estimate column count and rendered lines purely in Zsh arithmetic (0 forks).
    local -i _cols_avail=$(( COLUMNS > 4 ? COLUMNS : 80 ))
    local -i _max_len=1
    local _it
    local -a _sample
    if [[ -n $_displ_name_ ]]; then
      _sample=( "${_tmp_displ_[@]}" )
    else
      _sample=( "${_matches_[@]}" )
    fi
    local -i _sc=0
    for _it in "${_sample[@]}"; do
      (( ${#_it} > _max_len )) && _max_len=${#_it}
      (( ++_sc >= 64 )) && break
    done
    local -i _col_w=$(( _max_len + 2 ))
    local -i _nmatches_per_line_=$(( _cols_avail / _col_w ))
    local -i _wrap_single_line=0
    if (( _nmatches_per_line_ < 1 )); then
      _nmatches_per_line_=1
      _wrap_single_line=1
    fi
    if [[ -n $_displ_name_ && $_dopt_[1] == -ld ]]; then
      _nmatches_per_line_=1
    fi

    local -i _new_completion_lines_=$(( (_nmatches_ + _nmatches_per_line_ - 1) / _nmatches_per_line_ ))
    local -i _total_new_lines_=$(( _new_heading_lines_ + _new_completion_lines_ ))

    # Everything fits.
    if (( ! _wrap_single_line && _total_new_lines_ + $compstate[list_lines] <= _ZSH_PULSE_MAX_LINES )); then
      builtin compadd "$_xopts_[@]" "$_dopt_[@]" "$@"
      local -i _ret_=$?
      _zsh_pulse_ta_record_compadd "$_xopts_[@]" "$_dopt_[@]" "$@"
      return _ret_
    fi

    # Without an array of display strings, create one from the matches.
    if [[ -z $_displ_name_ ]]; then
      _displ_name_=_displ_
      _displ_=( "$_matches_[@]" )
      _dopt_=( -d $_displ_name_ )
    else
      _displ_name_=_tmp_displ_
      _dopt_=( "$_dopt_[1]" _tmp_displ_ )
    fi

    # If a match needs more than one line, make each match fit exactly one.
    if (( _wrap_single_line )); then
      # WORKAROUND: zsh treats a display string exactly $COLUMNS wide as
      # not fitting on one line.
      set -A $_displ_name_ ${(@mr:COLUMNS-1:)${(PA)_displ_name_}[@]//$'\n'/\n}
      _dopt_=( -ld $_displ_name_ )
    fi

    # Round down before subtracting, or the result is effectively rounded up.
    local -i _nmatches_that_fit_=$((
      ( _unused_lines_ - _new_heading_lines_ ) * _nmatches_per_line_
    ))

    local -i _nmatches_to_remove_=$#_matches_
    (( _nmatches_that_fit_ > 0 )) &&
        _nmatches_to_remove_=$(( $#_matches_ - _nmatches_that_fit_ ))

    if (( _nmatches_to_remove_ > 0 )); then
      # Reserve one line for the `(MORE)` marker.
      (( _nmatches_to_remove_++ ))
      (( _nmatches_to_remove_ > $#_matches_ )) &&
          _nmatches_to_remove_=$#_matches_

      _zsh_pulse_typeahead_compadd_disable

      # Always add a heading, even when no matches remain: a lone
      # `(MORE)` without any content makes no sense.
      (( _nmatches_to_remove_ >= $#_matches_ )) && _xopts_[1]=-x

      shift -p $_nmatches_to_remove_ _matches_ $_displ_name_
    fi

    _zsh_pulse_compadd_opts_len "$@"
    local -i _olen_=$?
    builtin compadd "$_xopts_[@]" "$_dopt_[@]" -a "$@[1,_olen_]" _matches_
    local -i _ret_=$?
    _zsh_pulse_ta_record_compadd "$_xopts_[@]" "$_dopt_[@]" -a "$@[1,_olen_]" _matches_
    return _ret_
  }

  # Extract the active command word at the cursor for opt-in skip-list checks.
  # Handles leading assignments (`FOO=bar cmd`), redirections, command
  # separators (`&&`, `||`, `|`, `;`), common precommand wrappers (`sudo`,
  # `env`, `command`, `builtin`, `noglob`, `exec`, `nice`, `time`), quoting,
  # and absolute paths (`/path/to/cmd`).
  _zsh_pulse_typeahead_command_word() {
    setopt localoptions extendedglob noglob
    local line=${1:-$LBUFFER}
    local -a words=( ${(z)line} )
    local assignment='[A-Za-z_][A-Za-z0-9_]#(+=|=)*'
    local has_non_redirect='*[^0-9<>&]*'
    local has_redirect='*[<>]*'
    local has_non_op='*[^|;&()]*'
    local -i i=1 n=${#words} want_cmd=1
    local cmd="" w plain

    while (( i <= n )); do
      w=${words[i]}
      if [[ -z $w ]]; then
        (( i++ ))
        continue
      fi
      if [[ $w != ${~has_non_redirect} && $w == ${~has_redirect} ]]; then
        (( i += 2 ))
        continue
      fi
      if [[ $w != ${~has_non_op} ]]; then
        want_cmd=1
        (( i++ ))
        continue
      fi
      if (( want_cmd )); then
        if [[ $w == ${~assignment} ]]; then
          (( i++ ))
          continue
        fi
        plain=${(Q)w}
        plain=${plain:t}
        case $plain in
          sudo|env|command|builtin|noglob|exec|nice|time|nocorrect)
            local wrapper=$plain
            (( i++ ))
            while (( i <= n )); do
              w=${words[i]}
              if [[ $w == ${~assignment} ]]; then
                (( i++ ))
                continue
              fi
              if [[ $wrapper == sudo && $w == -[ugCDRTUhprt] ]]; then
                (( i += 2 ))
                continue
              fi
              if [[ $wrapper == env && $w == -[uCS] ]]; then
                (( i += 2 ))
                continue
              fi
              if [[ $w == -* ]]; then
                (( i++ ))
                continue
              fi
              break
            done
            continue
            ;;
        esac
        cmd=$plain
        want_cmd=0
      fi
      (( i++ ))
    done
    REPLY=$cmd
  }

  # Core native-compsys execution helper shared by both the async worker and
  # the synchronous fallback.
  _zsh_pulse_typeahead_run_native() {
    emulate -L zsh
    setopt extendedglob noglob
    local curcontext="list-choices:::"
    local MENUSELECT MENUMODE

    (( $+functions[_main_complete] )) || return 0

    _ZSH_PULSE_PARTIAL_LIST=0
    _zsh_pulse_typeahead_max_lines "${1-}" "${2-}" || return 0

    compstate[insert]=''
    compstate[old_list]=''
    compstate[pattern_insert]=''
    compstate[list]='list force packed'
    compstate[list_max]=0

    autoload -Uz +X _describe 2>/dev/null

    if (( $+functions[compadd] )); then
      functions[_zsh_pulse_typeahead_compadd_old]="$functions[compadd]"
    fi
    functions[compadd]="$functions[_zsh_pulse_typeahead_compadd]"

    if (( $+functions[_describe] )); then
      functions[_zsh_pulse_typeahead_describe_old]="$functions[_describe]"
      functions[_describe]="$functions[_zsh_pulse_typeahead_describe]"
    fi

    {
      _main_complete
    } always {
      unfunction compadd comptags 2>/dev/null
      if (( $+functions[_zsh_pulse_typeahead_compadd_old] )); then
        functions[compadd]="$functions[_zsh_pulse_typeahead_compadd_old]"
        unfunction _zsh_pulse_typeahead_compadd_old
      fi
      if (( $+functions[_zsh_pulse_typeahead_describe_old] )); then
        functions[_describe]="$functions[_zsh_pulse_typeahead_describe_old]"
        unfunction _zsh_pulse_typeahead_describe_old
      fi

      unset MENUSELECT MENUMODE 2>/dev/null
      compstate[insert]=''
      _lastcomp[insert]=''
      compstate[pattern_insert]=''
      _lastcomp[pattern_insert]=''
      compstate[list_max]=0
      MENUSCROLL=0
    }
  }

  # Real-time type-ahead completion widget (synchronous fallback path).
  _zsh_pulse_typeahead_widget() {
    emulate -L zsh
    setopt extendedglob noglob

    _ZSH_PULSE_TYPEAHEAD_VISIBLE=0

    # Skip the preview for opted-out commands and for commands whose native
    # completer proved too slow recently. Tab completion is unaffected.
    local REPLY=""
    _zsh_pulse_typeahead_command_word "$BUFFER"
    local _zpl_cmd=$REPLY
    if [[ -n $_zpl_cmd ]]; then
      if (( ${_ZSH_PULSE_TYPEAHEAD_SKIP_COMMANDS[(Ie)$_zpl_cmd]} )); then
        return 2
      fi
      if (( _ZSH_PULSE_PREVIEW_TIMED && _ZSH_PULSE_TYPEAHEAD_BUDGET_MS > 0 )) && (( $+EPOCHREALTIME )); then
        local -i _zpl_now=${EPOCHSECONDS:-0}
        local -i _zpl_slow_at=${_ZSH_PULSE_TYPEAHEAD_SLOW[$_zpl_cmd]:-0}
        if (( _zpl_slow_at > 0 && _zpl_now - _zpl_slow_at < _ZSH_PULSE_TYPEAHEAD_SLOW_COOLDOWN )); then
          return 2
        fi
      fi
    fi

    # Never run typeahead if menu selection is already active or in progress.
    if [[ $KEYMAP == menuselect || $_ZSH_PULSE_MENU_ACTIVE == 1 ]] ||
       { (( $+builtins[zsh-pulse-complete] )) && zsh-pulse-complete --is-menu-active 2>/dev/null; }; then
      return 0
    fi

    (( $+functions[_main_complete] )) || return 0

    local -F _zpl_started=0
    local -F _zpl_elapsed_ms=0
    if (( _ZSH_PULSE_PREVIEW_TIMED && _ZSH_PULSE_TYPEAHEAD_BUDGET_MS > 0 )) && (( $+EPOCHREALTIME )); then
      _zpl_started=$EPOCHREALTIME
    fi

    {
      _zsh_pulse_typeahead_run_native
    } always {
      if (( _ZSH_PULSE_PREVIEW_TIMED && _ZSH_PULSE_TYPEAHEAD_BUDGET_MS > 0 )) && (( $+EPOCHREALTIME )) && (( _zpl_started > 0 )); then
        _zpl_elapsed_ms=$(( (EPOCHREALTIME - _zpl_started) * 1000 ))
        if (( _zpl_elapsed_ms > _ZSH_PULSE_TYPEAHEAD_BUDGET_MS )) && [[ -n $_zpl_cmd ]]; then
          _ZSH_PULSE_TYPEAHEAD_SLOW[$_zpl_cmd]=$EPOCHSECONDS
          [[ -n ${ZSH_PULSE_DEBUG-} ]] &&
            print -u2 -- "zsh-pulse: preview for '$_zpl_cmd' took ${_zpl_elapsed_ms%.*}ms (budget ${_ZSH_PULSE_TYPEAHEAD_BUDGET_MS}ms); skipping it for ${_ZSH_PULSE_TYPEAHEAD_SLOW_COOLDOWN}s"
        fi
      fi

      if (( _ZSH_PULSE_PARTIAL_LIST )); then
        builtin compadd -J -last- -x '%F{0}%K{12}(MORE)%f%k'
        _lastcomp[list_lines]=$compstate[list_lines]
      fi
    }

    if (( compstate[nmatches] > 0 && compstate[list_lines] > 0 )); then
      _ZSH_PULSE_TYPEAHEAD_VISIBLE=1
    else
      compstate[list]=''
    fi

    return 2
  }

  zle -C zsh-pulse-typeahead list-choices _zsh_pulse_typeahead_widget

  # -------------------------------------------------------------------------
  # Async zpty worker & NUL-delimited compadd replay
  # -------------------------------------------------------------------------
  _zsh_pulse_typeahead_ensure_dir() {
    if [[ -z $_ZSH_PULSE_TA_DIR || ! -d $_ZSH_PULSE_TA_DIR ]]; then
      local base="${XDG_RUNTIME_DIR:-${TMPDIR:-/tmp}}"
      _ZSH_PULSE_TA_DIR="${base%/}/zsh-pulse-ta-$$"
      if (( _ZSH_PULSE_TA_HAS_ZF )); then
        zf_mkdir -m 0700 -p -- "$_ZSH_PULSE_TA_DIR" 2>/dev/null || return 1
      else
        command mkdir -m 0700 -p -- "$_ZSH_PULSE_TA_DIR" 2>/dev/null || return 1
      fi
      _ZSH_PULSE_TA_REQ_FILE="$_ZSH_PULSE_TA_DIR/req"
      _ZSH_PULSE_TA_REPLY_FILE="$_ZSH_PULSE_TA_DIR/reply"
    fi
    return 0
  }

  _zsh_pulse_ta_worker_widget() {
    emulate -L zsh
    setopt extendedglob noglob
    compstate[vared]=''
    compstate[context]='command'
    _ZSH_PULSE_TA_CAPTURING=1
    _ZSH_PULSE_TA_BASE_SUBSHELL=$ZSH_SUBSHELL
    _ZSH_PULSE_TA_OUT=$_ZSH_PULSE_TA_REPLY_TMP
    _zsh_pulse_typeahead_run_native "$_ZSH_PULSE_TA_W_LINES" "$_ZSH_PULSE_TA_W_BUFLINES"
    _ZSH_PULSE_TA_CAPTURING=0
    _ZSH_PULSE_TA_W_NMATCHES=${compstate[nmatches]:-0}
    _ZSH_PULSE_TA_W_PARTIAL=${_ZSH_PULSE_PARTIAL_LIST:-0}
    return 2
  }
  zle -C _zsh_pulse_ta_worker_w list-choices _zsh_pulse_ta_worker_widget

  _zsh_pulse_ta_vared_init() {
    BUFFER=$_ZSH_PULSE_TA_W_BUF
    CURSOR=$_ZSH_PULSE_TA_W_CUR
    zle _zsh_pulse_ta_worker_w
    zle .accept-line
  }
  zle -N _zsh_pulse_ta_vared_init

  _zsh_pulse_typeahead_worker_loop() {
    setopt localoptions no_monitor no_notify extendedglob noglob
    typeset -gi _ZSH_PULSE_TA_IS_WORKER=1
    # Never run inherited parent zshexit hooks (such as temp-dir cleanup).
    zshexit_functions=()
    local debounce_ms=$1 timeout_ms=$2 use_ipc=${3:-0} req_file=${4:-} reply_file=${5:-}
    local reply_tmp="${reply_file}.tmp"
    local worker_pid=$sysparams[pid]
    local -F debounce_s=$(( debounce_ms / 1000.0 ))
    local req newer last_pwd="" last_done_gen=""
    local w_gen w_pwd w_lines w_buflines w_cols w_cur w_buf
    local _ZSH_PULSE_TA_REPLY_TMP=$reply_tmp
    local -a _ZSH_PULSE_TA_REQ_FIELDS=()
    local _ZSH_PULSE_TA_W_BUF="" _ZSH_PULSE_TA_W_LINES="" _ZSH_PULSE_TA_W_BUFLINES=""
    local -i _ZSH_PULSE_TA_W_CUR=0 _ZSH_PULSE_TA_W_NMATCHES=0 _ZSH_PULSE_TA_W_PARTIAL=0

    stty -echo -opost 2>/dev/null
    TRAPINT() { return 1 }
    print -r -- $'\n'"__ZPTA__:HELLO:${worker_pid}"

    local -i _zpl_eof=0 _zpl_aborted=0 _zpl_have_pending=0
    while (( ! _zpl_eof )); do
      if (( _zpl_have_pending )); then
        _zpl_have_pending=0
      else
        req=""
        _zpl_aborted=0
        {
          IFS= read -r req || _zpl_eof=1
        } always {
          if (( TRY_BLOCK_INTERRUPT )); then
            _zpl_eof=0
            _zpl_aborted=1
            TRY_BLOCK_INTERRUPT=0
            TRY_BLOCK_ERROR=0
          fi
        }
        if (( _zpl_aborted )); then
          if (( use_ipc )); then
            if zsh-pulse-complete --ta-req-has-newer="${last_done_gen:-0}" 2>/dev/null; then
              _zpl_have_pending=1
            fi
          elif [[ -r $req_file ]]; then
            local next_gen=""
            IFS= read -r -d '' next_gen < "$req_file" 2>/dev/null || true
            if [[ $next_gen == <-> && $next_gen != $last_done_gen ]]; then
              _zpl_have_pending=1
            fi
          fi
          continue
        fi
        (( _zpl_eof )) && break
        req=${req%$'\r'}
        [[ $req == QUIT ]] && break
        [[ $req == <-> ]] || continue
      fi

      # Sliding debounce inside the worker: zero extra timer processes/FDs.
      if (( debounce_ms > 0 )); then
        {
          while IFS= read -r -t $debounce_s newer; do
            newer=${newer%$'\r'}
            [[ $newer == QUIT ]] && return 0
            [[ $newer == <-> ]] && req=$newer
          done
        } always {
          if (( TRY_BLOCK_INTERRUPT )); then
            TRY_BLOCK_INTERRUPT=0
            TRY_BLOCK_ERROR=0
          fi
        }
      fi

      if (( use_ipc )); then
        zsh-pulse-complete --ta-req-read 2>/dev/null || continue
        w_gen=$_ZSH_PULSE_TA_REQ_FIELDS[1]
        w_pwd=$_ZSH_PULSE_TA_REQ_FIELDS[2]
        w_lines=$_ZSH_PULSE_TA_REQ_FIELDS[3]
        w_buflines=$_ZSH_PULSE_TA_REQ_FIELDS[4]
        w_cols=$_ZSH_PULSE_TA_REQ_FIELDS[5]
        w_cur=$_ZSH_PULSE_TA_REQ_FIELDS[6]
        w_buf=$_ZSH_PULSE_TA_REQ_FIELDS[7]
      else
        [[ -r $req_file ]] || continue
        {
          IFS= read -r -d '' w_gen
          IFS= read -r -d '' w_pwd
          IFS= read -r -d '' w_lines
          IFS= read -r -d '' w_buflines
          IFS= read -r -d '' w_cols
          IFS= read -r -d '' w_cur
          IFS= read -r -d '' w_buf
        } < "$req_file" || continue
      fi

      [[ $w_gen == <-> && $w_gen != $last_done_gen ]] || continue
      last_done_gen=$w_gen

      print -r -- $'\n'"__ZPTA__:RUN:${w_gen}"

      if [[ -n $w_pwd && $w_pwd != $last_pwd ]]; then
        builtin cd -q -- "$w_pwd" 2>/dev/null && last_pwd=$w_pwd
      fi

      LINES=${w_lines:-24}
      COLUMNS=${w_cols:-80}
      _ZSH_PULSE_TA_W_BUF=$w_buf
      _ZSH_PULSE_TA_W_CUR=${w_cur:-${#w_buf}}
      _ZSH_PULSE_TA_W_LINES=${w_lines:-24}
      _ZSH_PULSE_TA_W_BUFLINES=${w_buflines:-1}
      _ZSH_PULSE_TA_W_NMATCHES=0
      _ZSH_PULSE_TA_W_PARTIAL=0
      if (( use_ipc )); then
        zsh-pulse-complete --ta-reply-reset 2>/dev/null || continue
      else
        { : > "$reply_tmp"; } 2>/dev/null || continue
      fi

      local -i wd_pid=0
      _zpl_aborted=0
      {
        if (( timeout_ms > 0 )); then
          local -i to_cs=$(( timeout_ms / 10 ))
          local -F to_s=$(( timeout_ms / 1000.0 ))
          # Inherit SIG_IGN atomically across fork so SIGINT cancellation can
          # never race with the watchdog entering its timeout wait.
          TRAPINT() { return 0 }
          (
            setopt localoptions no_monitor no_notify
            trap '' INT
            exec </dev/null >/dev/null 2>&1
            if (( $+builtins[zselect] )); then
              # zselect returns 1 when the timeout expires normally (no FDs).
              zselect -t $to_cs
            else
              sleep $to_s || exit 0
            fi
            kill -TERM -- -$worker_pid 2>/dev/null
          ) &
          wd_pid=$!
          TRAPINT() { return 1 }
        fi

        local _dummy_buf=""
        vared -p "" -i _zsh_pulse_ta_vared_init _dummy_buf >/dev/null 2>&1 || true
      } always {
        TRAPINT() { return 1 }
        if (( TRY_BLOCK_INTERRUPT )); then
          _zpl_aborted=1
          TRY_BLOCK_INTERRUPT=0
          TRY_BLOCK_ERROR=0
        fi
        if (( wd_pid > 0 )); then
          kill -TERM $wd_pid 2>/dev/null
          wait $wd_pid 2>/dev/null
        fi
      }

      stty -echo -opost 2>/dev/null
      if (( _zpl_aborted )); then
        if (( use_ipc )); then
          zsh-pulse-complete --ta-reply-reset 2>/dev/null || true
        elif (( _ZSH_PULSE_TA_HAS_ZF )); then
          zf_rm -f -- "$reply_tmp" 2>/dev/null
        else
          command rm -f -- "$reply_tmp" 2>/dev/null
        fi
        print -r -- $'\n'"__ZPTA__:ABORT:${w_gen}"
      else
        if (( use_ipc )); then
          zsh-pulse-complete --ta-reply-commit 2>/dev/null || continue
        elif (( _ZSH_PULSE_TA_HAS_ZF )); then
          zf_mv -f -- "$reply_tmp" "$reply_file" 2>/dev/null
        else
          command mv -f -- "$reply_tmp" "$reply_file" 2>/dev/null
        fi
        print -r -- $'\n'"__ZPTA__:OK:${w_gen}:${_ZSH_PULSE_TA_W_PARTIAL}:${_ZSH_PULSE_TA_W_NMATCHES}"
      fi

      # Re-check for a newer request immediately: any wakeup line sent while
      # `vared` was running may have been consumed by `vared` from the slave PTY.
      if (( use_ipc )); then
        if zsh-pulse-complete --ta-req-has-newer="${last_done_gen:-0}" 2>/dev/null; then
          _zpl_have_pending=1
        fi
      elif [[ -r $req_file ]]; then
        local next_gen=""
        IFS= read -r -d '' next_gen < "$req_file" 2>/dev/null || true
        if [[ $next_gen == <-> && $next_gen != $last_done_gen ]]; then
          _zpl_have_pending=1
        fi
      fi
    done
  }

  _zsh_pulse_typeahead_stop() {
    local remove_dir=${1:-0}
    # Always unregister zle -F BEFORE zpty -d closes the master FD.
    if (( _ZSH_PULSE_TA_FD >= 0 )); then
      zle -F $_ZSH_PULSE_TA_FD 2>/dev/null
      _ZSH_PULSE_TA_FD=-1
    fi
    if (( _ZSH_PULSE_TA_PID > 0 )); then
      kill -TERM -- -$_ZSH_PULSE_TA_PID 2>/dev/null
      _ZSH_PULSE_TA_PID=0
    fi
    zpty -d "$_ZSH_PULSE_TA_PTY" 2>/dev/null
    _ZSH_PULSE_TA_STATE="idle"
    _ZSH_PULSE_TA_READ_BUF=""
    if (( remove_dir )) && [[ -n $_ZSH_PULSE_TA_DIR && -d $_ZSH_PULSE_TA_DIR ]]; then
      command rm -rf -- "$_ZSH_PULSE_TA_DIR" 2>/dev/null
      _ZSH_PULSE_TA_DIR=""
    fi
  }

  _zsh_pulse_typeahead_exit() {
    (( ${_ZSH_PULSE_TA_IS_WORKER:-0} )) && return 0
    _zsh_pulse_typeahead_stop 1
  }

  _zsh_pulse_typeahead_start() {
    (( _ZSH_PULSE_TA_HAS_ASYNC )) || return 1
    _zsh_pulse_typeahead_stop 0

    if (( ! _ZSH_PULSE_TA_USE_IPC )) &&
       [[ ${ZSH_PULSE_TA_IPC:-1} != 0 ]] &&
       (( $+builtins[zsh-pulse-complete] )); then
      if zsh-pulse-complete --ta-ipc-init 2>/dev/null && (( ${#_ZSH_PULSE_TA_IPC_FDS} == 2 )); then
        _ZSH_PULSE_TA_USE_IPC=1
        _ZSH_PULSE_TA_REPLY_FD=$_ZSH_PULSE_TA_IPC_FDS[2]
      fi
    fi

    if (( ! _ZSH_PULSE_TA_USE_IPC )); then
      _zsh_pulse_typeahead_ensure_dir || return 1
    fi

    local REPLY=""
    zpty -b "$_ZSH_PULSE_TA_PTY" _zsh_pulse_typeahead_worker_loop \
      "$_ZSH_PULSE_TYPEAHEAD_DEBOUNCE_MS" "$_ZSH_PULSE_TYPEAHEAD_TIMEOUT_MS" \
      "$_ZSH_PULSE_TA_USE_IPC" "$_ZSH_PULSE_TA_REQ_FILE" "$_ZSH_PULSE_TA_REPLY_FILE" \
      2>/dev/null || return 1

    if [[ -z $REPLY || $REPLY != <-> ]]; then
      zpty -d "$_ZSH_PULSE_TA_PTY" 2>/dev/null
      return 1
    fi

    _ZSH_PULSE_TA_FD=$REPLY
    _ZSH_PULSE_TA_STATE="idle"
    _ZSH_PULSE_TA_READ_BUF=""
    zle -F -w "$_ZSH_PULSE_TA_FD" _zsh_pulse_typeahead_on_ready

    if (( $+functions[add-zsh-hook] )); then
      add-zsh-hook zshexit _zsh_pulse_typeahead_exit 2>/dev/null
    fi
    return 0
  }

  # Always start/respawn the zpty worker from `precmd` (outside ZLE), because
  # Zsh inherits `zleactive=1` when forking inside a ZLE hook, which makes
  # `vared` fail with "ZLE cannot be used recursively (yet)".
  _zsh_pulse_typeahead_precmd() {
    (( _ZSH_PULSE_TA_HAS_ASYNC )) || return 0
    if (( _ZSH_PULSE_TA_FD < 0 )); then
      _zsh_pulse_typeahead_start 2>/dev/null || true
    fi
  }
  if (( $+functions[add-zsh-hook] )); then
    add-zsh-hook precmd _zsh_pulse_typeahead_precmd 2>/dev/null
  elif autoload -Uz add-zsh-hook 2>/dev/null; then
    add-zsh-hook precmd _zsh_pulse_typeahead_precmd 2>/dev/null
  fi

  _zsh_pulse_typeahead_apply_widget() {
    emulate -L zsh
    setopt extendedglob noglob

    _ZSH_PULSE_TYPEAHEAD_VISIBLE=0
    if (( ! _ZSH_PULSE_TA_USE_IPC )) && [[ ! -r $_ZSH_PULSE_TA_REPLY_FILE ]]; then
      return 2
    fi

    compstate[insert]=''
    compstate[old_list]=''
    compstate[pattern_insert]=''
    compstate[list]='list force packed'
    compstate[list_max]=0

    local tag n_opts disp_flag n_disp n_matches tok
    local -a rec_opts=() _zpl_disp=() _zpl_matches=()
    local -i k

    if (( _ZSH_PULSE_TA_USE_IPC )); then
      {
        while IFS= read -r -d '' tag; do
          [[ $tag == REC ]] || break
          rec_opts=()
          _zpl_disp=()
          _zpl_matches=()

          IFS= read -r -d '' n_opts || break
          for (( k=1; k<=n_opts; k++ )); do
            IFS= read -r -d '' tok || break 2
            rec_opts+=( "$tok" )
          done

          IFS= read -r -d '' disp_flag || break
          IFS= read -r -d '' n_disp || break
          for (( k=1; k<=n_disp; k++ )); do
            IFS= read -r -d '' tok || break 2
            _zpl_disp+=( "$tok" )
          done

          IFS= read -r -d '' n_matches || break
          for (( k=1; k<=n_matches; k++ )); do
            IFS= read -r -d '' tok || break 2
            _zpl_matches+=( "$tok" )
          done

          if [[ -n $disp_flag ]]; then
            if (( n_matches > 0 )); then
              builtin compadd "${rec_opts[@]}" "$disp_flag" _zpl_disp -- "${_zpl_matches[@]}"
            else
              builtin compadd "${rec_opts[@]}" "$disp_flag" _zpl_disp
            fi
          else
            if (( n_matches > 0 )); then
              builtin compadd "${rec_opts[@]}" -- "${_zpl_matches[@]}"
            else
              builtin compadd "${rec_opts[@]}"
            fi
          fi
        done
      } <&$_ZSH_PULSE_TA_REPLY_FD
    else
      {
        while IFS= read -r -d '' tag; do
          [[ $tag == REC ]] || break
          rec_opts=()
          _zpl_disp=()
          _zpl_matches=()

          IFS= read -r -d '' n_opts || break
          for (( k=1; k<=n_opts; k++ )); do
            IFS= read -r -d '' tok || break 2
            rec_opts+=( "$tok" )
          done

          IFS= read -r -d '' disp_flag || break
          IFS= read -r -d '' n_disp || break
          for (( k=1; k<=n_disp; k++ )); do
            IFS= read -r -d '' tok || break 2
            _zpl_disp+=( "$tok" )
          done

          IFS= read -r -d '' n_matches || break
          for (( k=1; k<=n_matches; k++ )); do
            IFS= read -r -d '' tok || break 2
            _zpl_matches+=( "$tok" )
          done

          if [[ -n $disp_flag ]]; then
            if (( n_matches > 0 )); then
              builtin compadd "${rec_opts[@]}" "$disp_flag" _zpl_disp -- "${_zpl_matches[@]}"
            else
              builtin compadd "${rec_opts[@]}" "$disp_flag" _zpl_disp
            fi
          else
            if (( n_matches > 0 )); then
              builtin compadd "${rec_opts[@]}" -- "${_zpl_matches[@]}"
            else
              builtin compadd "${rec_opts[@]}"
            fi
          fi
        done
      } < "$_ZSH_PULSE_TA_REPLY_FILE"
    fi

    if (( _ZSH_PULSE_TA_APPLY_PARTIAL )); then
      builtin compadd -J -last- -x '%F{0}%K{12}(MORE)%f%k'
      _lastcomp[list_lines]=$compstate[list_lines]
    fi

    compstate[insert]=''
    _lastcomp[insert]=''
    compstate[pattern_insert]=''
    _lastcomp[pattern_insert]=''
    compstate[list_max]=0
    MENUSCROLL=0

    if (( compstate[nmatches] > 0 && compstate[list_lines] > 0 )); then
      _ZSH_PULSE_TYPEAHEAD_VISIBLE=1
    else
      compstate[list]=''
    fi
    return 2
  }
  zle -C zsh-pulse-typeahead-apply list-choices _zsh_pulse_typeahead_apply_widget

  typeset -g _ZSH_PULSE_TA_CACHE_CTX=""
  typeset -g _ZSH_PULSE_TA_CACHE_QUERY=""
  typeset -gi _ZSH_PULSE_TA_CACHE_WIDX=0

  _zsh_pulse_typeahead_cache_ctx() {
    local buf=$1
    local unsafe='*['\''"\$`;&|()]*'
    if [[ $buf == ${~unsafe} ]]; then
      _ZSH_PULSE_TA_CACHE_CTX=""
      _ZSH_PULSE_TA_CACHE_WIDX=0
      _ZSH_PULSE_TA_CACHE_QUERY=""
      return 0
    fi
    if [[ $buf != *' '* ]]; then
      _ZSH_PULSE_TA_CACHE_CTX=""
      _ZSH_PULSE_TA_CACHE_WIDX=0
      _ZSH_PULSE_TA_CACHE_QUERY=$buf
    else
      local head="${buf% *} "
      local -a _ws=( ${(z)head} )
      _ZSH_PULSE_TA_CACHE_CTX=$head
      _ZSH_PULSE_TA_CACHE_WIDX=${#_ws}
      if [[ $buf == *' ' ]]; then
        _ZSH_PULSE_TA_CACHE_QUERY=""
      else
        _ZSH_PULSE_TA_CACHE_QUERY=${buf##* }
      fi
    fi
  }

  _zsh_pulse_typeahead_narrow_widget() {
    emulate -L zsh
    setopt extendedglob noglob
    _ZSH_PULSE_TYPEAHEAD_VISIBLE=0
    if (( ${#_zsh_pulse_matches[@]} == 0 )); then
      compstate[list]=''
      return 2
    fi
    compstate[insert]=''
    compstate[old_list]=''
    compstate[pattern_insert]=''
    compstate[list]='list force packed'
    compstate[list_max]=0
    builtin compadd -U -Q -d _zsh_pulse_descriptions -a _zsh_pulse_matches
    compstate[insert]=''
    _lastcomp[insert]=''
    compstate[pattern_insert]=''
    _lastcomp[pattern_insert]=''
    compstate[list_max]=0
    MENUSCROLL=0
    if (( compstate[nmatches] > 0 && compstate[list_lines] > 0 )); then
      _ZSH_PULSE_TYPEAHEAD_VISIBLE=1
    fi
    return 2
  }
  zle -C zsh-pulse-typeahead-narrow list-choices _zsh_pulse_typeahead_narrow_widget

  _zsh_pulse_typeahead_on_ready() {
    local fd=$1 err=$2
    if [[ -n $err ]]; then
      _zsh_pulse_typeahead_stop 0
      return 0
    fi
    if (( _ZSH_PULSE_TA_FD < 0 )) || [[ $fd != "$_ZSH_PULSE_TA_FD" ]]; then
      zle -F "$fd" 2>/dev/null
      return 0
    fi

    local chunk=""
    local -i got_any=0
    while zpty -rt "$_ZSH_PULSE_TA_PTY" chunk 2>/dev/null; do
      got_any=1
      _ZSH_PULSE_TA_READ_BUF+=$chunk
    done

    # On Linux PTYs, slave exit can wake zle -F with empty $2 and zero bytes
    # from zpty -rt. Check liveness immediately so zle -F can never spin.
    if (( ! got_any )); then
      if ! zpty -t "$_ZSH_PULSE_TA_PTY" 2>/dev/null; then
        _zsh_pulse_typeahead_stop 0
      fi
      return 0
    fi

    local line rest
    while [[ $_ZSH_PULSE_TA_READ_BUF == *$'\n'* ]]; do
      line=${_ZSH_PULSE_TA_READ_BUF%%$'\n'*}
      _ZSH_PULSE_TA_READ_BUF=${_ZSH_PULSE_TA_READ_BUF#*$'\n'}
      # vared may leave CR/terminal bytes around protocol lines; extract from
      # the sentinel token and strip all carriage returns.
      line=${line//$'\r'/}
      [[ $line == *__ZPTA__:* ]] || continue
      line="__ZPTA__:${line#*__ZPTA__:}"

      if [[ $line == __ZPTA__:HELLO:* ]]; then
        local pid=${line#__ZPTA__:HELLO:}
        [[ $pid == <-> ]] && _ZSH_PULSE_TA_PID=$pid
      elif [[ $line == __ZPTA__:RUN:* ]]; then
        local rgen=${line#__ZPTA__:RUN:}
        [[ $rgen == <-> ]] && _ZSH_PULSE_TA_STATE="running"
      elif [[ $line == __ZPTA__:ABORT:* ]]; then
        _ZSH_PULSE_TA_STATE="idle"
      elif [[ $line == __ZPTA__:OK:* ]]; then
        rest=${line#__ZPTA__:OK:}
        local r_gen=${rest%%:*}
        rest=${rest#*:}
        local r_partial=${rest%%:*}
        local r_nmatches=${rest#*:}
        _ZSH_PULSE_TA_STATE="idle"

        # Drop stale or unsafe replies.
        if [[ $r_gen != "$_ZSH_PULSE_TA_GEN" ]]; then
          continue
        fi
        if [[ "$BUFFER" != "$_ZSH_PULSE_TA_REQ_BUFFER" ]]; then
          continue
        fi
        if (( PENDING || KEYS_QUEUED_COUNT )); then
          continue
        fi
        if [[ $KEYMAP == menuselect || $_ZSH_PULSE_MENU_ACTIVE == 1 ]] ||
           { (( $+builtins[zsh-pulse-complete] )) && zsh-pulse-complete --is-menu-active 2>/dev/null; }; then
          continue
        fi

        _ZSH_PULSE_TA_APPLY_PARTIAL=${r_partial:-0}
        # Populate Rust candidate cache from this worker reply for instant
        # sub-10us narrowing on subsequent characters in the same word.
        if (( $+builtins[zsh-pulse-complete] )); then
          if (( _ZSH_PULSE_TA_USE_IPC )); then
            _zsh_pulse_typeahead_cache_ctx "$_ZSH_PULSE_TA_REQ_BUFFER"
            zsh-pulse-complete --ta-reply-store 2>/dev/null || true
          elif [[ -r $_ZSH_PULSE_TA_REPLY_FILE ]]; then
            _zsh_pulse_typeahead_cache_ctx "$_ZSH_PULSE_TA_REQ_BUFFER"
            zsh-pulse-complete --cache-store="$_ZSH_PULSE_TA_REPLY_FILE" 2>/dev/null || true
          fi
        fi
        local -a _saved_rh=( "${region_highlight[@]}" )
        _ZSH_PULSE_IN_TYPEAHEAD=1
        zle zsh-pulse-typeahead-apply 2>/dev/null
        _ZSH_PULSE_IN_TYPEAHEAD=0
        region_highlight=( "${_saved_rh[@]}" )
        zle -R 2>/dev/null
      fi
    done
  }
  zle -N _zsh_pulse_typeahead_on_ready

  _zsh_pulse_typeahead_cancel() {
    (( _ZSH_PULSE_TA_GEN++ ))
    _ZSH_PULSE_TYPEAHEAD_VISIBLE=0
    if [[ $_ZSH_PULSE_TA_STATE == running && _ZSH_PULSE_TA_PID -gt 0 ]]; then
      kill -INT -- -$_ZSH_PULSE_TA_PID 2>/dev/null || true
    fi
  }

  _zsh_pulse_typeahead_request() {
    emulate -L zsh
    setopt extendedglob noglob

    # If async is unavailable or disabled, run synchronous fallback.
    if (( ! _ZSH_PULSE_TA_HAS_ASYNC )); then
      local -a _saved_rh=( "${region_highlight[@]}" )
      _ZSH_PULSE_IN_TYPEAHEAD=1
      zle zsh-pulse-typeahead 2>/dev/null
      _ZSH_PULSE_IN_TYPEAHEAD=0
      region_highlight=( "${_saved_rh[@]}" )
      return 0
    fi

    # Opt-in skip list check (empty by default).
    if (( ${#_ZSH_PULSE_TYPEAHEAD_SKIP_COMMANDS} > 0 )); then
      local REPLY=""
      _zsh_pulse_typeahead_command_word "$BUFFER"
      if [[ -n $REPLY ]] && (( ${_ZSH_PULSE_TYPEAHEAD_SKIP_COMMANDS[(Ie)$REPLY]} )); then
        _zsh_pulse_typeahead_cancel
        return 0
      fi
    fi

    (( _ZSH_PULSE_TA_GEN++ ))
    _ZSH_PULSE_TA_REQ_BUFFER="$BUFFER"
    _ZSH_PULSE_TYPEAHEAD_VISIBLE=0

    # Instant Rust cache narrowing (< 10 us): when typing further within the
    # same word context, fuzzy-filter the cached batch immediately with zero
    # debounce wait and zero zpty round-trip.
    if (( $+builtins[zsh-pulse-complete] )); then
      _zsh_pulse_typeahead_cache_ctx "$BUFFER"
      if [[ -n $_ZSH_PULSE_TA_CACHE_QUERY ]]; then
        local -i _ta_max=${ZSH_PULSE_TYPEAHEAD_LINES:-16}
        if zsh-pulse-complete --cache-narrow --max=$_ta_max 2>/dev/null; then
          local -a _saved_rh=( "${region_highlight[@]}" )
          _ZSH_PULSE_IN_TYPEAHEAD=1
          zle zsh-pulse-typeahead-narrow 2>/dev/null
          _ZSH_PULSE_IN_TYPEAHEAD=0
          region_highlight=( "${_saved_rh[@]}" )
          return 0
        fi
      fi
    fi

    # If a previous completion is actively running (not just debouncing),
    # interrupt it after writing the new req_file so the worker immediately
    # picks up the latest generation without waiting for slow completers.
    local _zpl_was_running=0
    [[ $_ZSH_PULSE_TA_STATE == running ]] && _zpl_was_running=1

    if (( _ZSH_PULSE_TA_FD < 0 )); then
      # Only spawn inline when outside ZLE (e.g. non-interactive tests).
      # Inside ZLE, forking inherits `zleactive=1` which breaks `vared`;
      # `precmd` spawns/respawns the worker safely before the next prompt.
      if [[ -n ${WIDGET-} ]]; then
        return 0
      fi
      if ! _zsh_pulse_typeahead_start; then
        local -a _saved_rh=( "${region_highlight[@]}" )
        _ZSH_PULSE_IN_TYPEAHEAD=1
        zle zsh-pulse-typeahead 2>/dev/null
        _ZSH_PULSE_IN_TYPEAHEAD=0
        region_highlight=( "${_saved_rh[@]}" )
        return 0
      fi
    fi

    if (( _ZSH_PULSE_TA_USE_IPC )); then
      zsh-pulse-complete --ta-req-write 2>/dev/null || return 0
    else
      local req_tmp="${_ZSH_PULSE_TA_REQ_FILE}.tmp"
      # Wrap in a brace group so Zsh redirects the inner `>` open error to /dev/null.
      if ! {
        printf '%s\0%s\0%s\0%s\0%s\0%s\0%s\0' \
          "$_ZSH_PULSE_TA_GEN" "$PWD" "${LINES:-24}" "${BUFFERLINES:-1}" \
          "${COLUMNS:-80}" "${CURSOR:-0}" "$BUFFER" > "$req_tmp"
      } 2>/dev/null; then
        _zsh_pulse_typeahead_ensure_dir || return 0
        req_tmp="${_ZSH_PULSE_TA_REQ_FILE}.tmp"
        {
          printf '%s\0%s\0%s\0%s\0%s\0%s\0%s\0' \
            "$_ZSH_PULSE_TA_GEN" "$PWD" "${LINES:-24}" "${BUFFERLINES:-1}" \
            "${COLUMNS:-80}" "${CURSOR:-0}" "$BUFFER" > "$req_tmp"
        } 2>/dev/null || return 0
      fi
      if (( _ZSH_PULSE_TA_HAS_ZF )); then
        zf_mv -f -- "$req_tmp" "$_ZSH_PULSE_TA_REQ_FILE" 2>/dev/null || return 0
      else
        command mv -f -- "$req_tmp" "$_ZSH_PULSE_TA_REQ_FILE" 2>/dev/null || return 0
      fi
    fi

    if (( _zpl_was_running && _ZSH_PULSE_TA_PID > 0 )); then
      kill -INT -- -$_ZSH_PULSE_TA_PID 2>/dev/null || true
    else
      _ZSH_PULSE_TA_STATE="pending"
      zpty -w "$_ZSH_PULSE_TA_PTY" "$_ZSH_PULSE_TA_GEN" 2>/dev/null || _zsh_pulse_typeahead_stop 0
    fi
  }
fi

# -----------------------------------------------------------------------------
# 1. Hybrid Completer Integration
# -----------------------------------------------------------------------------

if (( has_autocomplete )); then
  _zsh_pulse_completer() {
    emulate -L zsh
    setopt extendedglob noglob

    # If completing an explicit path or a path fragment containing a slash or tilde,
    # use zsh-pulse's bounded filesystem scanner in Rust.
    # This guarantees immune execution on massive directories like /nix/store.
    if [[ "$PREFIX" == /* || "$PREFIX" == ./* || "$PREFIX" == ../* || "$PREFIX" == ~* || "$PREFIX" == */* ]]; then
      zsh-pulse-complete --paths-only --max=32
      if (( ${#_zsh_pulse_matches[@]} > 0 )); then
        local -a dirs files
        local -a dir_descs file_descs
        local i
        for (( i=1; i<=${#_zsh_pulse_matches[@]}; i++ )); do
          if [[ "${_zsh_pulse_kinds[i]}" == "directory" ]]; then
            dirs+=("${_zsh_pulse_matches[i]}")
            dir_descs+=("${_zsh_pulse_descriptions[i]}")
          else
            files+=("${_zsh_pulse_matches[i]}")
            file_descs+=("${_zsh_pulse_descriptions[i]}")
          fi
        done
        # Directories do not append a trailing space (-S ''); files add an auto-removable space (-q -S ' ')
        (( ${#dirs[@]} > 0 )) && compadd -U -S '' -V directories -X '%B%F{blue}[directories]%f%b' -d dir_descs -a dirs
        (( ${#files[@]} > 0 )) && compadd -U -q -S ' ' -V files -X '%B%F{cyan}[files]%f%b' -d file_descs -a files
        return 0
      fi
    fi

    # Fall through to _complete, preserving git, cargo, docker, flags, and all native tools.
    return 1
  }

  # Prepend zsh-pulse completer into Zsh's completer list if autocomplete is enabled.
  zstyle ':completion:*' completer _zsh_pulse_completer _complete
fi

# -----------------------------------------------------------------------------
# 2. History Search & Navigation (Fish Parity)
# -----------------------------------------------------------------------------

if (( has_history )); then
  typeset -g _ZSH_PULSE_SAVED_ACTIVE=0
  typeset -g _ZSH_PULSE_SAVED_BUFFER=""
  typeset -g _ZSH_PULSE_SAVED_CURSOR=0

  # Interactive multi-line history search menu widget (bound to Ctrl-R).
  # Preserves BUFFER and CURSOR so cancelled searches cleanly restore original command line.
  _zsh_pulse_history_widget() {
    emulate -L zsh
    setopt extendedglob noglob
    typeset -g _ZSH_PULSE_MENU_ACTIVE=1
    _ZSH_PULSE_SAVED_BUFFER="$BUFFER"
    _ZSH_PULSE_SAVED_CURSOR=$CURSOR
    _ZSH_PULSE_SAVED_ACTIVE=1
    zsh-pulse-complete --history-only --max=32
    if (( ${#_zsh_pulse_matches[@]} > 0 )); then
      IPREFIX=""
      PREFIX="$BUFFER"
      SUFFIX=""
      ISUFFIX=""
      local -a descs
      local maxw=$(( COLUMNS > 4 ? COLUMNS - 2 : 78 ))
      local d
      for d in "${_zsh_pulse_descriptions[@]}"; do
        if (( ${#d} > maxw )); then
          descs+=( "${d[1,maxw]}" )
        else
          descs+=( "$d" )
        fi
      done
      compadd -Q -U -l -V history -X '%B%F{magenta}[history search]%f%b' -d descs -a _zsh_pulse_matches
    fi
  }

  zle -C zsh-pulse-history-search menu-select _zsh_pulse_history_widget

  # Fish-style prefix search on Up/Down arrows:
  # - Searches backward/forward in history matching the prefix currently in BUFFER.
  # - Seamlessly navigates across multiline history entries without getting trapped.
  # - Restores original typed prefix when navigating back to the start of history.
  # - When actively editing within a multiline command, navigates lines until top/bottom.
  autoload -Uz up-line-or-beginning-search down-line-or-beginning-search 2>/dev/null
  zle -N up-line-or-beginning-search
  zle -N down-line-or-beginning-search

  typeset -g _zsh_pulse_hist_searching=0
  typeset -g _zsh_pulse_hist_orig_buffer=""
  typeset -gi _zsh_pulse_hist_orig_no=0
  typeset -gi _zsh_pulse_hist_cursor=0

  _zsh_pulse_up_line_or_search() {
    if (( _zsh_pulse_hist_searching )); then
      local -i saved_cursor=$CURSOR
      CURSOR=$_zsh_pulse_hist_cursor
      if zle .history-beginning-search-backward; then
        CURSOR=$#BUFFER
      else
        CURSOR=$saved_cursor
      fi
    elif [[ $LBUFFER == *$'\n'* ]]; then
      _zsh_pulse_hist_searching=0
      zle .up-line
    else
      _zsh_pulse_hist_orig_buffer="$BUFFER"
      _zsh_pulse_hist_cursor=$CURSOR
      _zsh_pulse_hist_orig_no=$HISTNO
      _ZSH_PULSE_LAST_TYPEAHEAD=""
      _ZSH_PULSE_TYPEAHEAD_VISIBLE=0
      zle -Rc 2>/dev/null
      if zle .history-beginning-search-backward; then
        _zsh_pulse_hist_searching=1
        CURSOR=$#BUFFER
      else
        zle up-line-or-beginning-search 2>/dev/null || zle .up-line-or-history
      fi
    fi
  }

  zle -N up-line-or-search _zsh_pulse_up_line_or_search

  _zsh_pulse_down_line_or_select() {
    if (( _zsh_pulse_hist_searching )); then
      CURSOR=$_zsh_pulse_hist_cursor
      if zle .history-beginning-search-forward && (( HISTNO < _zsh_pulse_hist_orig_no )); then
        CURSOR=$#BUFFER
      else
        BUFFER="$_zsh_pulse_hist_orig_buffer"
        CURSOR=$_zsh_pulse_hist_cursor
        _zsh_pulse_hist_searching=0
      fi
    elif [[ $RBUFFER == *$'\n'* ]]; then
      _zsh_pulse_hist_searching=0
      zle .down-line
    else
      _zsh_pulse_hist_searching=0
      if (( _ZSH_PULSE_TYPEAHEAD_VISIBLE == 1 )) &&
         [[ -n $_ZSH_PULSE_LAST_TYPEAHEAD && "$BUFFER" == "$_ZSH_PULSE_LAST_TYPEAHEAD" ]]; then
        zle menu-select -w 2>/dev/null || zle down-line-or-beginning-search 2>/dev/null || zle .down-line-or-history
      else
        zle down-line-or-beginning-search 2>/dev/null || zle .down-line-or-history
      fi
    fi
  }

  zle -N down-line-or-select _zsh_pulse_down_line_or_select
fi

# -----------------------------------------------------------------------------
# 4. Fish-Style Autosuggestion Acceptance (Full Line & Word-by-Word)
# -----------------------------------------------------------------------------

if (( has_autosuggest )); then
  # Forward-char / Right-Arrow widget: accepts the entire ghost text at end of line.
  _zsh_pulse_forward_char_or_accept() {
    if [[ -n $POSTDISPLAY && $CURSOR -ge $#BUFFER ]]; then
      BUFFER="$BUFFER$POSTDISPLAY"
      CURSOR=$#BUFFER
      unset POSTDISPLAY
    else
      zle .forward-char
    fi
  }

  zle -N forward-char _zsh_pulse_forward_char_or_accept
  zle -N end-of-line _zsh_pulse_forward_char_or_accept

  # Forward-word / Alt-Right / Alt-F: accepts the next word/path/flag segment of ghost text (Fish parity).
  _zsh_pulse_forward_word_or_accept() {
    if [[ -n $POSTDISPLAY && $CURSOR -ge $#BUFFER ]]; then
      if [[ $POSTDISPLAY =~ '^([[:space:]]*[^[:space:]/=-]+[[:space:]/=-]*|[[:space:]/=-]+)' ]]; then
        local word="$MATCH"
        BUFFER="$BUFFER$word"
        CURSOR=$#BUFFER
        POSTDISPLAY="${POSTDISPLAY#$word}"
        zle -R
        return
      fi
    fi
    zle .forward-word
  }

  zle -N forward-word _zsh_pulse_forward_word_or_accept
fi

# -----------------------------------------------------------------------------
# 5. Tab Behavior: Expand the Full Native Completion List
# -----------------------------------------------------------------------------

if (( has_autocomplete )); then
  # The typeahead preview is only a preview. The first Tab replaces it with
  # the full, uncapped completion list (which may paginate); it does not
  # spend a keystroke hiding the preview first.
  _zsh_pulse_tab() {
    _ZSH_PULSE_LAST_TYPEAHEAD=""
    (( $+functions[_zsh_pulse_typeahead_cancel] )) && _zsh_pulse_typeahead_cancel
    _ZSH_PULSE_TYPEAHEAD_VISIBLE=0
    # The typeahead widget leaves `_lastcomp` populated. Without clearing
    # it, `expand-or-complete` treats the preview as the current list and
    # jumps straight into menu selection (inserting the first candidate).
    # Clearing it makes the first Tab expand the common prefix and list the
    # full, uncapped completion set instead.
    _lastcomp=()
    zle expand-or-complete
  }

  zle -N zsh-pulse-tab _zsh_pulse_tab
fi

# -----------------------------------------------------------------------------
# 6. Key Bindings (main, emacs, viins, vicmd, menuselect)
# -----------------------------------------------------------------------------

_zsh_pulse_bind_all() {
  local widget="$1"
  shift
  local key
  for key; do
    bindkey -M main "$key" "$widget" 2>/dev/null || bindkey "$key" "$widget" 2>/dev/null
    bindkey -M emacs "$key" "$widget" 2>/dev/null
    bindkey -M viins "$key" "$widget" 2>/dev/null
  done
}

# Up-Arrow / History search & Down-Arrow
if (( has_history )); then
  _zsh_pulse_bind_all up-line-or-search '^[[A' '^[OA' '^P'
  bindkey -M vicmd 'k' up-line-or-search 2>/dev/null
  bindkey -M vicmd '^[[A' up-line-or-search 2>/dev/null
  bindkey -M vicmd '^[OA' up-line-or-search 2>/dev/null

  _zsh_pulse_bind_all down-line-or-select '^[[B' '^[OB' '^N'
  bindkey -M vicmd 'j' down-line-or-select 2>/dev/null
  bindkey -M vicmd '^[[B' down-line-or-select 2>/dev/null
  bindkey -M vicmd '^[OB' down-line-or-select 2>/dev/null

  # Interactive history search (Ctrl-R):
  # If fzf or fzf-history-widget is present:
  # Shell-pulse checks if fzf-history-widget is defined (e.g. sourced via 'fzf --zsh'
  # in ~/.zshrc) or if fzf is available in PATH. When detected, zsh-pulse preserves
  # and invokes the official fzf-history-widget (or non-destructive fzf wrapper),
  # guaranteeing that the user's fzf setup is never clobbered.
  # If fzf is not present (or when ZSH_PULSE_USE_FZF=0), zsh-pulse binds its
  # native sub-microsecond in-memory history search widget (zsh-pulse-history-search).
  local use_fzf=0
  if [[ ${ZSH_PULSE_USE_FZF:-1} != (0|[fF][aA][lL][sS][eE]|[oO][fF][fF]|[nN][oO]) && -z ${ZSH_PULSE_TEST:-} ]]; then
    if (( $+widgets[fzf-history-widget] )); then
      use_fzf=1
    elif (( $+commands[fzf] )); then
      use_fzf=2
    fi
  fi

  if (( use_fzf == 1 )); then
    _zsh_pulse_bind_all fzf-history-widget '^R'
    bindkey -M vicmd '^R' fzf-history-widget 2>/dev/null
  elif (( use_fzf == 2 )); then
    _zsh_pulse_fzf_history_widget() {
      setopt localoptions noglobsubst noposixbuiltins pipefail no_aliases extendedglob 2>/dev/null
      local selected
      selected=$(fc -rl 1 | awk '{ cmd=$0; sub(/^[ \t]*[0-9]+\*?[ \t]+/, "", cmd); if (!seen[cmd]++) print $0 }' |
        fzf --height 40% --tiebreak=index --query="$LBUFFER" +m)
      local ret=$?
      if [[ $ret -eq 0 && -n "$selected" ]]; then
        BUFFER="${selected##[[:space:]]#[0-9]##\*#[[:space:]]##}"
        CURSOR=$#BUFFER
      fi
      zle reset-prompt
      return $ret
    }
    zle -N _zsh_pulse_fzf_history_widget
    _zsh_pulse_bind_all _zsh_pulse_fzf_history_widget '^R'
    bindkey -M vicmd '^R' _zsh_pulse_fzf_history_widget 2>/dev/null
  else
    _zsh_pulse_bind_all zsh-pulse-history-search '^R'
    bindkey -M vicmd '^R' zsh-pulse-history-search 2>/dev/null
  fi
fi

# Autocomplete & tab bindings
if (( has_autocomplete || has_history )); then
  # Safe abort & accept widgets for menu selection to reset _ZSH_PULSE_MENU_ACTIVE
  # and restore original command line buffer on cancellation (Esc / Ctrl-C / Tab).
  _zsh_pulse_menuselect_abort() {
    if (( _ZSH_PULSE_SAVED_ACTIVE )); then
      BUFFER="$_ZSH_PULSE_SAVED_BUFFER"
      CURSOR=$_ZSH_PULSE_SAVED_CURSOR
      _ZSH_PULSE_SAVED_BUFFER=""
      _ZSH_PULSE_SAVED_ACTIVE=0
    fi
    typeset -g _ZSH_PULSE_MENU_ACTIVE=0
    _zsh_pulse_hist_searching=0
    _ZSH_PULSE_TYPEAHEAD_VISIBLE=0
    zle -Rc 2>/dev/null
  }
  zle -N _zsh_pulse_menuselect_abort

  _zsh_pulse_menuselect_accept() {
    typeset -g _ZSH_PULSE_MENU_ACTIVE=0
    _ZSH_PULSE_SAVED_BUFFER=""
    _ZSH_PULSE_SAVED_ACTIVE=0
    _zsh_pulse_hist_searching=0
    _ZSH_PULSE_TYPEAHEAD_VISIBLE=0
    zle .accept-line
  }
  zle -N _zsh_pulse_menuselect_accept

  # Tab (full native list) & Shift-Tab (reverse)
  _zsh_pulse_bind_all zsh-pulse-tab '^I'
  bindkey -M menuselect '^I' _zsh_pulse_menuselect_abort 2>/dev/null
  bindkey -M menuselect '^C' _zsh_pulse_menuselect_abort 2>/dev/null
  bindkey -M menuselect '^G' _zsh_pulse_menuselect_abort 2>/dev/null
  bindkey -M menuselect '\e' _zsh_pulse_menuselect_abort 2>/dev/null
  bindkey -M menuselect '^M' _zsh_pulse_menuselect_accept 2>/dev/null
  bindkey -M menuselect '^J' _zsh_pulse_menuselect_accept 2>/dev/null
  bindkey -M menuselect '\r' _zsh_pulse_menuselect_accept 2>/dev/null

fi

# Ghost text acceptance
if (( has_autosuggest )); then
  _zsh_pulse_bind_all forward-char '^[[C' '^[OC' '^F'
  _zsh_pulse_bind_all end-of-line '^E'
  _zsh_pulse_bind_all forward-word '^[f' '^[^[[C' '^[[1;3C' '^[[1;5C'
fi

# Menu selection navigation: single keystroke per candidate
if (( has_autocomplete || has_history )); then
  bindkey -M menuselect '^[[A' up-line-or-history 2>/dev/null
  bindkey -M menuselect '^[OA' up-line-or-history 2>/dev/null
  bindkey -M menuselect '^P' up-line-or-history 2>/dev/null
  bindkey -M menuselect 'k' up-line-or-history 2>/dev/null

  bindkey -M menuselect '^[[B' down-line-or-history 2>/dev/null
  bindkey -M menuselect '^[OB' down-line-or-history 2>/dev/null
  bindkey -M menuselect '^N' down-line-or-history 2>/dev/null
  bindkey -M menuselect 'j' down-line-or-history 2>/dev/null

  bindkey -M menuselect '^[[C' forward-char 2>/dev/null
  bindkey -M menuselect '^[OC' forward-char 2>/dev/null
  bindkey -M menuselect '^F' forward-char 2>/dev/null
  bindkey -M menuselect 'l' forward-char 2>/dev/null

  bindkey -M menuselect '^[[D' backward-char 2>/dev/null
  bindkey -M menuselect '^[OD' backward-char 2>/dev/null
  bindkey -M menuselect '^B' backward-char 2>/dev/null
  bindkey -M menuselect 'h' backward-char 2>/dev/null

  bindkey -M menuselect '^R' up-line-or-history 2>/dev/null
  _zsh_pulse_bind_all reverse-menu-complete '^[[Z'
  [[ -n "$terminfo[kcbt]" ]] && _zsh_pulse_bind_all reverse-menu-complete "$terminfo[kcbt]"
  bindkey -M menuselect '^[[Z' reverse-menu-complete 2>/dev/null
  [[ -n "$terminfo[kcbt]" ]] && bindkey -M menuselect "$terminfo[kcbt]" reverse-menu-complete 2>/dev/null
fi

unfunction _zsh_pulse_bind_all 2>/dev/null

# -----------------------------------------------------------------------------
# 7. Recent Directories Tracking
# -----------------------------------------------------------------------------

if (( has_autocomplete )); then
  _zsh_pulse_chpwd_clear_cache() {
    if (( $+builtins[zsh-pulse-complete] )); then
      zsh-pulse-complete --cache-clear 2>/dev/null || true
      zsh-pulse-complete --set-cwd 2>/dev/null || true
    fi
  }
  _zsh_pulse_preexec_capture() {
    typeset -g _ZSH_PULSE_LAST_CMD="$1"
  }
  _zsh_pulse_precmd_record() {
    local -i _rc=$?
    if (( $+builtins[zsh-pulse-complete] )); then
      if [[ -n ${_ZSH_PULSE_LAST_CMD-} ]]; then
        zsh-pulse-complete --record-history=$_rc 2>/dev/null || true
        _ZSH_PULSE_LAST_CMD=""
      fi
      # Persist any newly learned subcommands synchronously outside ZLE.
      zsh-pulse-complete --flush-subcommands 2>/dev/null || true
    fi
  }
  autoload -Uz chpwd_recent_dirs cdr add-zsh-hook 2>/dev/null
  if (( $+functions[chpwd_recent_dirs] )); then
    add-zsh-hook chpwd chpwd_recent_dirs
  fi
  if (( $+functions[add-zsh-hook] )); then
    add-zsh-hook chpwd _zsh_pulse_chpwd_clear_cache
    add-zsh-hook preexec _zsh_pulse_preexec_capture
    add-zsh-hook precmd _zsh_pulse_precmd_record
  fi
fi
