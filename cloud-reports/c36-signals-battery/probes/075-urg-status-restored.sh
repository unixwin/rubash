trap 'echo hit >&2; false' URG
kill -URG $$
printf '%s\n' "$?"
