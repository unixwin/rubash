a=(A 'b c' a)
shopt -s dotglob
n=2
printf '[%s]' "${v:-${a[@]/%?/$(((1 > ${#a[*]}) + 1))}}" d/*/[ab]$(($(printf %s $((${#a[0]} * 2))) % 2 + 1)).?xt "$((n + 1))"
