a=(ba aaa 'x y')
g='a*'
b=("${a[@]^^[ab]}" d/*/$(printf %s "$g").* "$((${u:-4} * 2))")
printf '%s\n' "${#b[@]}" "${b[@]}"
