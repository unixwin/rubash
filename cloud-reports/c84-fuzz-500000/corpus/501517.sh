a=(ba aaa 'x y')
shopt -s globstar
n=3
printf '%s\n' "${v:-${a[*]#a*}}" d/**/a*$(($(printf %s $((${u:-2} + 1))) % 2 + 1)) $((($(printf %s $((4)))?${u:-2}:n))) >&2
