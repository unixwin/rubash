(trap 'echo pipe=$?' EXIT; kill -PIPE "$BASHPID")
echo parent=$?
