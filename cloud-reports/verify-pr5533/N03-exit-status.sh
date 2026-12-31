trap 'printf "exit=%s\n" "$?" >&2' EXIT
trap 'printf "caught\n" >&2; exit 37' TERM
kill -TERM $$
echo unreachable
