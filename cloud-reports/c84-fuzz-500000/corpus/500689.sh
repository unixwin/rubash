a=('a b' '' aba)
p='a'
set -- "${a[*]/%$p/$((2 * 2))}" "${a[@]^a}" d/{a,b}*.txt
printf '%s\n' "$#" "$@"
