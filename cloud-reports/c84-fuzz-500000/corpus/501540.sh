a=('' 'a*' 'a:a')
x='a b a'
r=x
set -- 'a b' '' ba
b=(${u-$(cat <(printf '%s:' ${a[*]/a/${n:-Z}} "${!r}" d/*/${u:-.*}.?xt))} "${@//a/B}")
printf '%s\n' "${#b[@]}" "${b[@]}"
