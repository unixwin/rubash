a=(ba aaa 'x y')
n=2
g='[!x]*'
set -- d/${u:-[ab]?}* "${a[$(($(printf %s $((n & 3))) & 3))%3]}" d/*/$(printf %s "$g").txt
printf '%s\n' "$#" "$@"
