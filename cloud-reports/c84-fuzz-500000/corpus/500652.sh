shopt -s nullglob
a=('' 'a*' 'a:a')
n=4
s=$(printf '%s\n' $(printf '%s:' d/a' '*.* "${a[@]^^[ab]}" "${a[@]}") "$(($(printf %s $((${u:-$((${u:-3} % 3))} & 3)))))" "$((n * 2))")
printf '%s\n' "${s//a/_}"
