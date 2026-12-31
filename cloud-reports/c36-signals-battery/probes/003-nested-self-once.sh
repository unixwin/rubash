depth=0
trap 'echo up-$depth; if ((depth++ == 0)); then kill -USR1 $$; fi; echo down-$depth' USR1
kill -USR1 $$
