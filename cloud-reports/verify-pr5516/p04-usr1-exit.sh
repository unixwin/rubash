(trap 'echo usr1=$?; exit 3' EXIT; kill -USR1 "$BASHPID")
echo parent=$?
