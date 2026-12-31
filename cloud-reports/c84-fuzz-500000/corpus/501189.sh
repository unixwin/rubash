a=(ba aaa 'x y')
set -- '' 'a*' 'x y'
b=(${a[@]/a/<&>} d/*/z?.?xt $((${#@} - 3)))
printf '%s\n' "${#b[@]}" "${b[@]}"
