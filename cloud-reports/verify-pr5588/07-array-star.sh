IFS=,
a=("${!EPOCH*}")
printf '%d\n' "${#a[@]}"
printf '<%s>\n' "${a[@]}"
