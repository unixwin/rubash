a=('a b' '' aba)
n=5
x='a  B'
set -- a bb aba
shopt -s globstar
cat < <(printf '%s:' "$(cat <(printf '%s\n' "${a[$((n))%3]}" ${#x} "${a[1]}"))" "$*" d/**/z?.*)
