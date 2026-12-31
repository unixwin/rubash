msg=$(trap 'echo payload' URG; kill -URG "$BASHPID"; echo end)
printf '[%s]\n' "$msg"
