# The rest of slt-dev, after the lines that set SLC_BIN and client.
# The system daemon serves windows of the system and development builds while
# both speak one protocol. With another protocol this window needs its own
# daemon. Taking the running one over closes the windows of the system build, so
# that waits for a command of the user.
system=${SLT_SYSTEM:-/run/current-system/sw/bin}
protocol() {
    [[ $("$1" --version 2>/dev/null) =~ protocol\ ([0-9]+) ]] && echo "${BASH_REMATCH[1]}"
}
if [[ -z ${SUBLINE_TERMINALD:-} && -x $system/subline-terminald ]]; then
    ours=$(protocol "$client") || ours=
    theirs=$(protocol "$system/subline-terminal") || theirs=
    if [[ -n $ours && $ours == "$theirs" ]]; then
        export SUBLINE_TERMINALD=$system/subline-terminald
    elif [[ ${1:-} != daemon && ${1:-} != help && ${1:-} != --* ]]; then
        running=$("$client" daemon status 2>/dev/null) || true
        if [[ $running == restartable\ protocol=* && $running != "restartable protocol=$ours "* ]]; then
            running=${running#restartable protocol=}
            cat >&2 <<END
slt-dev: the running session daemon speaks protocol ${running%% *} and this build $ours.
Its sessions can go on with this build:
    slt-dev daemon restart
Windows and slc of the other build then close or go offline. Open them again with slt-dev.
To leave that daemon alone, try this build with sessions of its own:
    SUBLINE_TERMINAL_SOCKET=\$XDG_RUNTIME_DIR/slt-dev.sock slt-dev
END
            exit 1
        fi
    fi
fi
exec "$client" "$@"
