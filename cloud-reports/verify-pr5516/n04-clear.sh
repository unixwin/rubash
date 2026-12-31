(trap 'echo stale' EXIT; trap - EXIT; kill -TERM "$BASHPID"; echo unreachable)
echo parent=$?
