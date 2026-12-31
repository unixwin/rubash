shopt -s dotglob
g='[ab]?'
a=('a b' '' aba)
x='a/a.b'
n=1
cat <(printf '<%s>\n' "${v:-d/*/$g.*}" ${#a[1]} $((${#x} - $(printf %s $((n % 3))))))
