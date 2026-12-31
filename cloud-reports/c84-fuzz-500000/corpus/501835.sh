a=(ba aaa 'x y')
n=2
shopt -s nullglob
g='a?'
cat <(printf '[%s]' "${v:-${v:-$(($((${u:-$((${#a[1]} & 3))} * 2)) * 2))}}" ${a[*]: -1:$(((5 == n) * 2))} d/*/$(printf %s "$g")*)
