set -- 'a b' '' ba
s=$(printf '%s\n' "$((${u:-$((3 * 2))}))" "${@: -2}")
printf '%s\n' "${s//a/_}"
