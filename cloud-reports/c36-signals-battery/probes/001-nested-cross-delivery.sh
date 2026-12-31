trap 'echo inner' USR2
trap 'echo enter; kill -USR2 $$; echo leave' USR1
kill -USR1 $$
echo resumed
