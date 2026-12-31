trap 'printf "<resize>"' WINCH
kill -SIGWINCH $$
echo returned-$?
