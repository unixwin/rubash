trap 'echo c' CHLD
trap '/bin/true; echo u' USR1
kill -USR1 $$
