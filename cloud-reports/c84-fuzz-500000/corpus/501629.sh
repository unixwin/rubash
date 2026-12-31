x='Az ab'
r=x
a=(A 'b c' a)
n=2
set -- ${!r} "${x/a/}" d/[!b]*.?xt $((${#a[*]} + n))
printf '%s\n' "$#" "$@"
