( trap 'echo trapped' QUIT; kill -QUIT "$BASHPID"; echo live ) &
wait "$!"
echo job-$?
