set -- A 'ab c' a
a=(ba aaa 'x y')
cat <(cat <(printf '%s:' "${@:1:2}" ${a[@]/#?/$((${#@} % 3))}))
