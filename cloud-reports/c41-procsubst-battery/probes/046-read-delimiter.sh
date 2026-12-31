IFS= read -r -d : val < <(printf 'brass:tin')
printf '[%s]\n' "$val"
