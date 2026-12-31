shopt -s dotglob
n=1
a=(ba aaa 'x y')
p='[aB]'
for i in d/[ab]$((n % 2 + 1))* "${a[@]/$p/<&>}" "$(($(printf %s $((${u:-1} + 1))) & 3))"; do printf '<%s>\n' "$i"; done
