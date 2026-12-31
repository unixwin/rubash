mapfile -t cuts < <(printf 'reed\nrush'; exit 8)
echo "${#cuts[@]}"
wait "$!"
