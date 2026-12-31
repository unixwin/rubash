(trap 'echo cleanup=$?' EXIT; trap 'echo caught=$?' TERM; kill -TERM "$BASHPID"; echo alive; exit 4)
echo parent=$?
