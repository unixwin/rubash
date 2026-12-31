x='Az ab'
a=(ba aaa 'x y')
n=2
shopt -s dotglob
g='a?'
b=("${x:+${a[@]: -1:$((n % 3))}}" d/*/$(printf %s "$g") d/a*.?xt)
printf '%s\n' "${#b[@]}" "${b[@]}"
