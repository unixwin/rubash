x='a:b:c'
set -- a bb aba
a=('a b' '' aba)
n=2
r=x
cat <(printf '%s\n' "$(printf '%s:' "${x:-${@: -2}}" "${a[$((${u:-$((n * 2))}))%3]}")" "${!r}" ${a[$(((5 != ${#x})))%3]})
