IFS= read -r -d '' name < <(printf 'wet\000dry')
printf '%s\n' "$name"
