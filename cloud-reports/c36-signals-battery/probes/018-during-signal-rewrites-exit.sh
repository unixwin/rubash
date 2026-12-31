trap 'echo old' EXIT
trap 'trap "echo revised" EXIT; exit 31' TERM
kill -TERM $$
echo after
