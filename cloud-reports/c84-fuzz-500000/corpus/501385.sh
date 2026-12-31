set -- 'a b' '' ba
a=('' 'a*' 'a:a')
cat <(cat <(printf '[%s]' $(printf '%s:' "${@:1:2}" ${@: -2}) ${a[$((${#@}))%3]}))
