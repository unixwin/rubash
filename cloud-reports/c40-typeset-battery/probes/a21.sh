# Assign multiline mapfile output to a lowercase indexed array
declare -al snippets
mapfile -t snippets <<< $'Ab\nCd'
printf '<%s>\n' "${snippets[@]}"
