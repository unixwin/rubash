x='a b a'
set -- '' 'a*' 'x y'
a=(ba aaa 'x y')
b=(d/*.* "${#x}" $((${#@} + ${#a[@]})))
printf '%s\n' "${#b[@]}" "${b[@]}"
