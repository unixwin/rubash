declare -A streams
streams[left]=<(printf hop) streams[right]=>(cat)
printf '%s %s\n' "${streams[left]}" "${streams[right]}"
