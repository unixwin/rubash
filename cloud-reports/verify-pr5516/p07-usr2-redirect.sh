(trap 'echo cleanup=$?' EXIT; echo body; kill -USR2 "$BASHPID") >&2
echo parent=$?
