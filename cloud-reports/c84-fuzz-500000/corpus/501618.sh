set -- A 'ab c' a
x='a b a'
n=1
a=(ba aaa 'x y')
cat <(printf '[%s]' "${#@}" "${@: -2}" $((${#x} * (n?${#@}:${#a[*]}))))
