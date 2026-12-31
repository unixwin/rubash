set -- 'a b' '' ba
a=('a b' '' aba)
n=5
set -- "${v:-${v:-d/*/[ab]?.?xt}}" ${@: -2} $((${#a[1]} * (n + n)))
printf '%s\n' "$#" "$@"
