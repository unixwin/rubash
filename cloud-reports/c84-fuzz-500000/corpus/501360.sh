shopt -s nullglob
a=(ba aaa 'x y')
set -- a bb aba
n=4
s=$(printf '[%s]' d/${u:-a' '*}.?xt "${a[$(((${u:-4}?${#@}:n)))%3]}" d/a*$(($((4 + 1)) % 2 + 1)))
printf '%s\n' "${s//a/_}"
