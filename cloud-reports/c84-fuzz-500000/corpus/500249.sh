a=('a b' '' aba)
shopt -s nullglob
n=2
s=$(printf '<%s>\n' "$(printf '<%s>\n' "${a[$((${u:-2} * 2))%3]}" d/a*$((${u:-$((${u:-5} * 2))} % 2 + 1))*)" "${a[$(((n - ${u:-2}) % 3))%3]}")
printf '%s\n' "${s//a/_}"
