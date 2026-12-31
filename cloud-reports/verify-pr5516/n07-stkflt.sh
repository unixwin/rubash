(trap 'echo stkflt=$?' EXIT; kill -STKFLT "$BASHPID"; echo unreachable)
echo parent=$?
