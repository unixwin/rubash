x='a b a'
r=x
n=4
set -- "${!r}" "${!r}" $((${#x} - (n & ${u:-5})))
printf '%s\n' "$#" "$@"
