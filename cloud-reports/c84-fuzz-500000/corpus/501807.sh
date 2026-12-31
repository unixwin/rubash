x='a  B'
r=x
set -- '' 'a*' 'x y'
a=('a b' '' aba)
n=4
printf '<%s>\n' $(cat <(printf '%s\n' "${!r}" ${2:-x} ${a[$((n))%3]}) <(printf '<%s>\n' "$((($(printf %s $((${u:-5} % 3)))?n:5) + 1))" "${@//a/B}" ${x/#?/})) "${x%%a*}"
