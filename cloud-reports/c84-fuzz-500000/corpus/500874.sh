a=('' 'a*' 'a:a')
n=4
g='[!x]*'
s=$(printf '%s:' "${a[$(($(printf %s $((n * 2))) * 2))%3]}" d/$g.?xt)
printf '%s\n' "${s//a/_}"
