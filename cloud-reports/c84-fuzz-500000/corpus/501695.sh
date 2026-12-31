set -- 'a b' '' ba
x='abBA'
p='a?'
a=('a b' '' aba)
n=2
printf '[%s]' "${@//a/B}" "${x/#$p/}" ${a[*]/?/X} $((${#a[*]} - n)) >&2
