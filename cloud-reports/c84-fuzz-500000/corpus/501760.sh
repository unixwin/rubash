a=('a b' '' aba)
n=3
set -- "${a[@]%[aA]?}" "${#a[0]}" $((${#a[1]} + $(printf %s $((n * 2)))))
printf '%s\n' "$#" "$@"
