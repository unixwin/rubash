shopt -s nullglob
x='a*b?'
a=(A 'b c' a)
set -- A 'ab c' a
n=5
b=(${v:-d/*/?[12].?xt} "${x@Q}" "${a[*]/%?/${n:-Z}}" $((${#@} - n)))
printf '%s\n' "${#b[@]}" "${b[@]}"
