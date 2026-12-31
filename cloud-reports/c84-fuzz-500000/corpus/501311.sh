a=(A 'b c' a)
set -- A 'ab c' a
n=3
for i in "${a[@]##[aA]?}" "${a[*]%%*a}" $((${#@} + (${u:-4} == n))); do printf '<%s>\n' "$i"; done
