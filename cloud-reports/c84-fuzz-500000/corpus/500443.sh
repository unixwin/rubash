x='a:b:c'
p='*a'
set -- 'a b' '' ba
n=1
for i in ${x##$p} "${2:-x}" $((${#@} - (n - n))); do printf '<%s>\n' "$i"; done
