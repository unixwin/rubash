shopt -s nullglob
g='a?'
a=(A 'b c' a)
p='?'
x='a b a'
set -- 'a b' '' ba
for i in "${v:-$(printf '[%s]' d/$g.txt "${a[1]/#$p/}")}" "${x/a/$((${u:-$((${#a[1]} * 2))}))}" "${@:1:2}"; do printf '<%s>\n' "$i"; done
