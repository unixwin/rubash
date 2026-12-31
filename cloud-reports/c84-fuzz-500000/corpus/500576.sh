a=('a b' '' aba)
p='*a'
shopt -s dotglob
g='a?'
x='aba'
n=2
cat <(printf '<%s>\n' "${v:-${a[@]//$p/$((2))}}" d/$(printf %s "$g")*) <(printf '<%s>\n' ${a[1]/a/X} "$(($(printf %s $(((0?${#x}:n) + 1))) % 3))")
