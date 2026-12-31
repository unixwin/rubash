(set -u; trap 'echo start=$?; echo "$missing"; echo unreachable' EXIT; kill -TERM "$BASHPID")
echo parent=$?
