a=(A 'b c' a)
n=4
x='a  B'
p='a?'
set -- 'a b' '' ba
shopt -s nullglob
printf '<%s>\n' "$(printf '%s\n' ${a[*]//[ab]/$((${u:-$((n % 3))} * 2))} ${x#$p} > >(cat))" "${@//a/B}" d/?$(((${#a[@]}?${#a[1]}:${u:-5}) % 2 + 1)).?xt
