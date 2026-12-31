trap 'echo before' WINCH
kill -WINCH $$
trap - SIGWINCH
kill -WINCH $$
echo after
