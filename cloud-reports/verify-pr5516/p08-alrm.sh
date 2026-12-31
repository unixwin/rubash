(trap 'echo alarm=$?' EXIT; kill -ALRM "$BASHPID"; echo unreachable)
rc=$?
echo parent=$rc
exit "$rc"
