a=('' 'a*' 'a:a')
shopt -s nocaseglob
x='a b a'
r=x
printf '%s:' "${a[1]/%[ab]/${n:-Z}}" d/[ab]?.txt "${!r}" $((${#a[*]} * (${u:-1} - ${u:-2}))) >&2
