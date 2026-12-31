a=('' 'a*' 'a:a')
x='abBA'
s=$(printf '<%s>\n' "${a[1]:-${x//a/${n:-Z}}}" "${x^^}" "${#a[0]}")
printf '%s\n' "${s//a/_}"
