set -- '' 'a*' 'x y'
a=('' 'a*' 'a:a')
n=4
x='a:b:c'
p='a?'
printf '%s:' "$(cat <(cat <(printf '%s:' "${u-${v:-$((${#@} + 1))}}" ${a[@]%%*a} "${a[$(($(printf %s $((n & 3))) % 3))%3]}")))" "${x//$p/$(($(printf %s $((n + 1)))))}"
