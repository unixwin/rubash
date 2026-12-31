x='a b a'
r=x
a=(ba aaa 'x y')
cat <(printf '<%s>\n' "$(printf '<%s>\n' "${!r}" "${a[1]^a}")" ${a[$(((${u:-5} != 4)))%3]})
