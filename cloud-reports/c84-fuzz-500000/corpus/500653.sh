a=('a b' '' aba)
x='a b a'
set -- "$((2 + 1))" ${#a[1]} ${x//[ab]/<&>}
printf '%s\n' "$#" "$@"
