shopt -s nocaseglob
shopt -s dotglob
n=5
a=('a b' '' aba)
cat <(printf '%s:' d/*/${u:-.*}* d/${u:-*}.* d/[ab]$(((n + ${u:-2}) % 2 + 1))*) <(printf '<%s>\n' "${a[1]}" d/?$((${u:-4} % 2 + 1)).?xt)
