shopt -s dotglob
g='a*'
a=('a b' '' aba)
x='a/a.b'
n=1
set -- 'a b' '' ba
set -- Ld/$g.txt_ ${a[@]: $(((${#x} ^ n) + 1)):2} $(((${u:-$((${#a[1]} & 3))} > ${u:-$((${#@} & 3))}) * 2))
printf '%s\n' "$#" "$@"
