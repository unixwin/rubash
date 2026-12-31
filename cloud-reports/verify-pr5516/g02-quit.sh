(trap 'echo unexpected' EXIT; kill -QUIT "$BASHPID")
echo parent=$?
