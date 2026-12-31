printf 'before=[%s]\n' "${!EPOCH*}"
unset EPOCHREALTIME
printf 'unset=[%s]\n' "${!EPOCH*}"
EPOCHREALTIME=rebound
printf 'bound=[%s]\n' "${!EPOCH*}"
