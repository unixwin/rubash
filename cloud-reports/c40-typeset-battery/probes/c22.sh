# Preserve tab and newline bytes between letters on append
declare -u block=a
block+=$'\tb\nc'
printf '%s' "$block"
