shopt -s globstar
a=(A 'b c' a)
set -- A 'ab c' a
n=3
b=(d/**/[ab]? ${a[1]^^[ab]} $((${#@} - n)))
printf '%s\n' "${#b[@]}" "${b[@]}"
