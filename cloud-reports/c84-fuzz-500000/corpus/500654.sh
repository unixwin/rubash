a=(A 'b c' a)
x='a  B'
b=($(cat <(printf '%s:' "${a[*]%%*a}" "${a[@]//[ab]/<&>}")) "${x%*a}")
printf '%s\n' "${#b[@]}" "${b[@]}"
