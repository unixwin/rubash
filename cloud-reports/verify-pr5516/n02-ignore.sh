(trap 'echo cleanup=$?' EXIT; trap '' TERM; kill -TERM "$BASHPID"; echo alive=$?; exit 6)
echo parent=$?
