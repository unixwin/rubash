trap 'echo u' USR1
kill -USR1 $$ $$
