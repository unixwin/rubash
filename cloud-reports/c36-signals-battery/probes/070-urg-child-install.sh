( trap 'echo local' URG; kill -23 "$BASHPID"; echo inside )
kill -URG $$
echo outside
