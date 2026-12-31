a=(start "${!EPOCH@}" end)
printf '%d\n' "${#a[@]}"
printf '<%s>\n' "${a[@]}"
