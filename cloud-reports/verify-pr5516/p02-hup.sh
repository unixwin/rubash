(trap 'echo hup=$?' EXIT; false; kill -HUP "$BASHPID"; echo unreachable)
echo parent=$?
