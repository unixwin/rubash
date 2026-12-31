read -r kind < <(echo 'ash'; exit 14)
printf '%s/' "$kind"
wait "$!"
