# Uppercase a quoted expansion while preserving spaces
word='Rain in May'
declare -u line="$word"
printf '<%s>\n' "$line"
