shopt -s nullglob
g='a?'
a=('' 'a*' 'a:a')
n=4
b=(d/*/$(printf %s "$g").txt "${a[$(($((n & 3)) & 3))%3]}" "${a[$((n))%3]}")
printf '%s\n' "${#b[@]}" "${b[@]}"
