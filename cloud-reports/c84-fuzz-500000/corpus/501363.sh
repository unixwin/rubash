x=''
a=('a b' '' aba)
shopt -s nullglob
g='?'
cat <(cat <(printf '<%s>\n' "${x: 1:$((${#a[1]} * 2))}" d/*/$g*))
