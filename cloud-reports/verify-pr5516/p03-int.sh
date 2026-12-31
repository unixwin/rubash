(trap 'printf "int=%s" "$?" >&2' EXIT; kill -INT "$BASHPID"; echo unreachable)
echo parent=$?
