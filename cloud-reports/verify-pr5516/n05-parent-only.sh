trap 'echo outer=$?' EXIT
(kill -HUP "$BASHPID")
echo parent=$?
