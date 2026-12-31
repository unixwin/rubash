trap 'trap "" USR2; kill -USR2 $$; echo shielded' USR2
kill -USR2 $$
kill -USR2 $$
trap -p USR2
