a=(A 'b c' a)
g='?'
shopt -s globstar
n=4
cat <(printf '%s:' "${a[1]:-d/*/$g.txt}" d/**/[ab]$((n % 2 + 1))*)
