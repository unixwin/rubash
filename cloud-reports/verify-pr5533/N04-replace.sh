trap 'echo first; trap "echo replacement" USR1' USR1
kill -USR1 $$
kill -USR1 $$
