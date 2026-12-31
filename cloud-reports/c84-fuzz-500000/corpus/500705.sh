a=('' 'a*' 'a:a')
p='a?'
set -- '' 'a*' 'x y'
x='aba'
for i in "$(cat <(cat <(printf '<%s>\n' L${a[@]%$p}:$# "${@//a/B}" ${x^^})))" "${@: -2}" d/{a,b}**; do printf '<%s>\n' "$i"; done
