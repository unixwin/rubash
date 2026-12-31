x='a  B'
r=x
a=('' 'a*' 'a:a')
n=1
shopt -s nocaseglob
p='?b*'
cat <(printf '%s\n' "$(printf '%s:' "${v:-${!r}}" "${a[$((n & 3))%3]}" $((${u:-4} & 3)))" "${a[@]}" "${a[$(((${u:-4}?5:n)))%3]}") <(printf '%s:' d/a*$(((4 * n) % 2 + 1)).* "${a[1]/%$p/<&>}")
