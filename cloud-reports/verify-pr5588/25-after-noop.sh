:
printf '%s|%s|%s|%s|%s|%s|%s\n' "${!EPOCH*}" "${!RANDOM*}" "${!SRANDOM*}" "${!SECONDS*}" "${!LINENO*}" "${!GROUPS*}" "${!PIPESTATUS*}"
