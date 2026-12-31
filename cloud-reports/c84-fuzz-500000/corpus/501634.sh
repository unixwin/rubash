shopt -s nocaseglob
a=('' 'a*' 'a:a')
n=2
s=$(printf '<%s>\n' d/*/[ab]$((${#a[*]} % 2 + 1)) $((n % 3)))
printf '%s\n' "${s//a/_}"
