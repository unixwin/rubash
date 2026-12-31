x='Az ab'
a=('a b' '' aba)
n=4
set -- ${v:-${#x}} "${x%%[aA]?}" "${a[$(((${#a[1]} ^ n) + 1))%3]}"
printf '%s\n' "$#" "$@"
