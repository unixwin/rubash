a=(A 'b c' a)
s=$(printf '[%s]' ${#a[0]} "${a[@]^^[ab]}")
printf '%s\n' "${s//a/_}"
