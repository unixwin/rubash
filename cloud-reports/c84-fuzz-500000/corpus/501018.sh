a=('' 'a*' 'a:a')
n=1
x='a:b:c'
set -- A 'ab c' a
cat <(cat <(printf '%s:' $(cat <(printf '%s:' "$(printf '%s:' "${w:=${a[@]##a*}}" "$(((${u:-1} & n) * 2))")" ${x##*a} "${#@}")) "$((${u:-1}))"))
