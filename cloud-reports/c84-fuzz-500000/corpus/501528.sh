a=(ba aaa 'x y')
s=$(printf '%s\n' "$(($(printf %s $((${u:-$((${#a[*]}))} & 3))) % 3))" "${a[@]}")
printf '%s\n' "${s//a/_}"
