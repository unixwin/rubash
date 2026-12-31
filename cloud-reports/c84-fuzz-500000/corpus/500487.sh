x='Az ab'
r=x
n=4
a=('a b' '' aba)
set -- "$(printf '%s\n' "$(cat <(printf '%s\n' "${!r}" $(((n == $(printf %s $((${#a[0]} % 3)))) * 2)) "${a[1]: -1:1}"))" ${a[*]#a*})" $((${#a[1]} % 3))
printf '%s\n' "$#" "$@"
