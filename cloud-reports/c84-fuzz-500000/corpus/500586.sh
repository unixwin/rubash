a=(ba aaa 'x y')
s=$(printf '<%s>\n' "${a[1]%[aA]?}" d/${u:-z?}.*)
printf '%s\n' "${s//a/_}"
