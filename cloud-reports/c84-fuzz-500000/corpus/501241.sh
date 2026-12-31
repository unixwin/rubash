set -- A 'ab c' a
x=''
a=('a b' '' aba)
cat <(printf '%s:' "$@" "${x@U}" $((${#x} - ${#a[1]})))
