x='Az ab'
a=('a b' '' aba)
shopt -s nullglob
set -- '' 'a*' 'x y'
b=("$(printf '<%s>\n' $(printf '<%s>\n' "${x: -1:1}" "${a[$((${u:-4} % 3))%3]}") d/${u:-*}.?xt "${@:1:2}" > >(cat))" d/${u:-.*}.*)
printf '%s\n' "${#b[@]}" "${b[@]}"
