shopt -s nullglob
g='a*'
a=('' 'a*' 'a:a')
set -- A 'ab c' a
b=(d/$g ${a[@]/#?/$((${#@} % 3))})
printf '%s\n' "${#b[@]}" "${b[@]}"
