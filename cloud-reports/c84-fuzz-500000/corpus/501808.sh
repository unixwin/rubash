a=(A 'b c' a)
shopt -s dotglob
g='[ab]?'
printf '<%s>\n' $(cat <(printf '%s\n' ${#a[1]} "${a[*]%*a}")) d/*/$(printf %s "$g")* ${a[@]^^[ab]}
