a=(A 'b c' a)
set -- '' 'a*' 'x y'
x='a:b:c'
set -- $(cat <(printf '%s:' "${a[@]@U}" "${#@}")) ${#x} "${a[$(((${u:-4} == ${u:-5}) & 3))%3]}"
printf '%s\n' "$#" "$@"
