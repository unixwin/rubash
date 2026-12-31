trap 'echo main' URG
( trap '' URG; kill -URG "$BASHPID"; echo ignored )
kill -URG $$
