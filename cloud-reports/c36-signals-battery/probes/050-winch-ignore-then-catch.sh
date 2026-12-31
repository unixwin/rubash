trap '' WINCH
kill -WINCH $$
trap 'echo enabled' SIGWINCH
kill -WINCH $$
