x='a/a.b'
set -- A 'ab c' a
a=('a b' '' aba)
printf '%s:' "$(cat <(printf '%s:' "${x: 1:$(((${#@} == 2)))}" ${a[$((5 & 3))%3]} ${#a[*]}))" "${x,,}"
