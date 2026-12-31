shopt -s dotglob
x='a b a'
r=x
a=('' 'a*' 'a:a')
printf '%s:' d/[ab]$((${u:-1} % 2 + 1)) "${!r}" "${a[@]#[aA]?}"
