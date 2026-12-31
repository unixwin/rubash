x='abBA'
r=x
set -- a bb aba
a=('a b' '' aba)
b=("${!r}" "$*" ${x/%a/<&>} $((${#a[*]} - 4)))
printf '%s\n' "${#b[@]}" "${b[@]}"
