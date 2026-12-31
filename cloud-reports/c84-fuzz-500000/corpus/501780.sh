a=('a b' '' aba)
shopt -s globstar
g='[!x]*'
printf '%s:' "${a[1]:-d/a*$(($(printf %s $((${#a[@]} + 1))) % 2 + 1)).*}" d/?$(((3 & ${u:-3}) % 2 + 1)) d/**/$(printf %s "$g")*
