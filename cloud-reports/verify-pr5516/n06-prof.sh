(trap 'echo prof=$?' EXIT; kill -PROF "$BASHPID"; echo unreachable)
echo parent=$?
