(trap 'echo unexpected' EXIT; kill -KILL "$BASHPID")
echo parent=$?
