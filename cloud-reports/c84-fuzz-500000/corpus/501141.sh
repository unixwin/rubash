a=('a b' '' aba)
n=3
x='a:b:c'
p='?b*'
shopt -s nocaseglob
g='*'
cat <(printf '[%s]' "$(printf '[%s]' ${a[$(((n?3:${#a[0]}) * 2))%3]} "${a[@]: -1:2}" $((${u:-2} & 3)))" d/?$((5 % 2 + 1)) ${x^^}) <(printf '%s:' "${a[@]/#$p/X}" d/$g.?xt)
