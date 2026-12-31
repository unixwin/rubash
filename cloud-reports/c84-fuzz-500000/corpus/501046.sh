x='Az ab'
r=x
a=('a b' '' aba)
shopt -s nullglob
n=5
printf '%s\n' ${!r} "${a[*]}" d/?$(($((n & 3)) % 2 + 1)).txt > >(cat)
