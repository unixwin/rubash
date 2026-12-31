g() {
    (trap 'echo term=$?; return 7' EXIT; kill -TERM "$BASHPID")
    echo function=$?
}
g
echo parent=$?
