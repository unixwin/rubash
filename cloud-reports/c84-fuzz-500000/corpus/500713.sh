a=(ba aaa 'x y')
set -- 'a b' '' ba
n=3
for i in "${v:-${#a[@]}}" "${a[*]/#a/X}" $((${#@} * (${u:-2}?${u:-2}:n))); do printf '<%s>\n' "$i"; done
