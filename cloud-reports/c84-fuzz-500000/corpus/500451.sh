a=('' 'a*' 'a:a')
n=5
x='abBA'
set -- '' 'a*' 'x y'
cat <(printf '<%s>\n' a"$(cat <(cat <(printf '%s\n' ${a[@],,} "$(((n == n)))" "$(($((n)) % 3))")))"R "${x##*a}" "${a[@]@Q}") <(printf '%s:' $((${u:-3} % 3)) "${#@}")
