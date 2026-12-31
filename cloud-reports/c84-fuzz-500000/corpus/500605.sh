a=(A 'b c' a)
n=2
x='a  B'
for i in "${a[$(($(printf %s $((n % 3)))))%3]}" ${x%*a}; do printf '<%s>\n' "$i"; done
