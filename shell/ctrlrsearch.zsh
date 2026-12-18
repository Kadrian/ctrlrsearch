# ctrlrsearch: shell history for Ctrl-R and arrow-up.
# Printed by `ctrlrsearch init zsh`.

zmodload zsh/datetime

# One id per shell: `session` in the history, and what "this session" means
# in the picker. Made here and not by `init`, so that a saved copy of this
# script still gives every shell its own; 32 hex digits, time first, like the
# ids of the entries. Not exported: a shell started from this one is another
# session.
typeset -g __ctrlrsearch_session
printf -v __ctrlrsearch_session '%012x%05x%05x%05x%05x' \
    $(( EPOCHSECONDS * 1000 )) $(( $$ % 1048576 )) $RANDOM $RANDOM $RANDOM
typeset -g __ctrlrsearch_id= __ctrlrsearch_typed=

autoload -Uz add-zsh-hook

# When a line is entered: keep it as typed. By the time preexec sees the
# line, HIST_REDUCE_BLANKS may have taken its leading space away.
__ctrlrsearch_addhistory() {
    __ctrlrsearch_typed=$1
    return 0
}

# Before a command runs: record it. $1 is the line.
__ctrlrsearch_preexec() {
    # HISTORY_IGNORE keeps a command out, as it does from zsh's history
    # file. Matched before the options below, with the user's own, as zsh
    # matches it: EXTENDED_GLOB and the like change what a pattern means.
    local ignored=0
    [[ -n ${HISTORY_IGNORE-} && $1 == ${~HISTORY_IGNORE} ]] && ignored=1
    # The user's options are not ours: with ERR_EXIT, a failing `start`
    # would close the shell.
    emulate -L zsh
    local typed=$__ctrlrsearch_typed
    __ctrlrsearch_id= __ctrlrsearch_typed=
    # A leading space keeps a command out of the history, as with zsh's own
    # HIST_IGNORE_SPACE.
    [[ -z $1 || $1 == [[:space:]]* || $typed == [[:space:]]* ]] && return 0
    (( ignored )) && return 0
    (( $+commands[ctrlrsearch] )) || return 0
    # The line goes in on standard input, not as an argument: a process's
    # arguments are there for others to see, other users in `ps` and
    # whatever logs the processes started. `print` is built in and starts
    # none. Not a here-string either, which zsh writes to a temporary file.
    __ctrlrsearch_id=$(print -rn -- "$1" | CTRLRSEARCH_SESSION=$__ctrlrsearch_session command ctrlrsearch start) ||
        __ctrlrsearch_id=
    return 0
}

# After it: add exit status and duration. In the background and detached, so
# the next prompt never waits for it.
__ctrlrsearch_precmd() {
    local ret=$?
    emulate -L zsh
    [[ -n $__ctrlrsearch_id ]] || return 0
    (command ctrlrsearch end --exit $ret -- $__ctrlrsearch_id &) >/dev/null 2>&1
    __ctrlrsearch_id=
    return 0
}

# Opens the picker below the prompt. It draws on the terminal and writes the
# choice to fd 3: "run" or "edit", a line break, the command. Fails if there
# is no picker to be had; then $1, a widget of zsh's own, steps in.
__ctrlrsearch_pick() {
    emulate -L zsh
    local fallback=$1 out ret
    shift
    # A widget's standard input is /dev/null and its output is captured here,
    # so the picker gets the terminal by name. $TTY, not /dev/tty: macOS
    # cannot wait for input on /dev/tty. Errors go the way of the choice,
    # to be shown below the prompt instead of across it. The prompt's text
    # goes in the environment, not the arguments, as the line does in
    # preexec.
    out=$(CTRLRSEARCH_SESSION=$__ctrlrsearch_session CTRLRSEARCH_QUERY=$BUFFER command ctrlrsearch search --result-fd 3 "$@" 3>&1 >$TTY <$TTY 2>&3)
    ret=$?
    # The picker switched bracketed paste off on its way out; the line editor
    # wants it the way it was.
    print -rn -- ${zle_bracketed_paste[1]} >$TTY
    if (( ret != 0 )); then
        # A history that cannot be read must not take arrow-up away.
        zle reset-prompt
        zle -M -- "${out:-ctrlrsearch failed}"
        zle $fallback
        return 0
    fi
    case $out in
        (run$'\n'*) BUFFER=${out#*$'\n'} ;;
        (edit$'\n'*) BUFFER=${out#*$'\n'}; CURSOR=${#BUFFER} ;;
    esac
    zle reset-prompt
    [[ $out == run$'\n'* ]] && zle accept-line
    return 0
}

__ctrlrsearch_search() {
    __ctrlrsearch_pick history-incremental-search-backward
}

__ctrlrsearch_up() {
    # In a command of several lines, arrow-up moves up a line, as always;
    # from its first line it opens the picker.
    if [[ $LBUFFER == *$'\n'* ]]; then
        zle up-line
    else
        __ctrlrsearch_pick up-line-or-history --up
    fi
}

add-zsh-hook zshaddhistory __ctrlrsearch_addhistory
add-zsh-hook preexec __ctrlrsearch_preexec
add-zsh-hook precmd __ctrlrsearch_precmd
zle -N ctrlrsearch-search __ctrlrsearch_search
zle -N ctrlrsearch-up __ctrlrsearch_up
