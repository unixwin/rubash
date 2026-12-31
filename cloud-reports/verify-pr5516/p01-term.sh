(trap 'echo X' EXIT; kill -TERM $BASHPID); echo $?
