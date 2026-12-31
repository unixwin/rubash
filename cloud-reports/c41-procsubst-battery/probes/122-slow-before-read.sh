read -r phrase < <(sleep .04; echo 'late bus')
printf 'got=%s' "$phrase"
