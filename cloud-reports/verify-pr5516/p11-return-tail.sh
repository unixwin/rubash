f() {
    (trap 'echo before=$?; return 7; echo after=$?' EXIT; kill -TERM "$BASHPID")
    echo function=$?
}
f
echo parent=$?
