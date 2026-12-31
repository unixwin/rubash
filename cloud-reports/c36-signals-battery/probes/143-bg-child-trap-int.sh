( trap 'echo trapped' INT; kill -INT "$BASHPID"; echo live ) &
wait "$!"
echo job-$?
