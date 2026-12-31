trap 'echo back; trap "" USR1; kill -USR1 $$' USR2
trap 'echo forward; kill -USR2 $$; echo return' USR1
kill -USR1 $$
