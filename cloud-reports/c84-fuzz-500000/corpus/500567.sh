a=(ba aaa 'x y')
x='Az ab'
n=4
p='*a'
cat <(printf '[%s]' "${v:-${a[@]//[ab]/X}}" "${x##[aA]?}" $((${#a[*]} + (3 ^ n)))) <(printf '%s:' ${a[@]#$p} $((${u:-5})))
