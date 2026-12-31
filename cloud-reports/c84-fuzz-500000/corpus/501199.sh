shopt -s nullglob
g='a*'
a=('' 'a*' 'a:a')
n=4
b=(d/$g "${a[$(((${u:-5} & n) % 3))%3]}")
printf '%s\n' "${#b[@]}" "${b[@]}"
