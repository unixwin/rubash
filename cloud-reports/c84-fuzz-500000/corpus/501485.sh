shopt -s nullglob
a=(A 'b c' a)
b=(${v:-d/*/z?.?xt} ${a[@]: -1:1} $((${#a[1]} - ${u:-1})))
printf '%s\n' "${#b[@]}" "${b[@]}"
