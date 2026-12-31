n=5
a=(A 'b c' a)
set -- pre"${w:=$((n & 3))}"R "${a[@]: 1:1}"
printf '%s\n' "$#" "$@"
