(
    trap 'echo outer=$?' EXIT
    (trap 'echo inner=$?' EXIT; kill -15 "$BASHPID")
    echo observed=$?
    exit 8
)
echo parent=$?
