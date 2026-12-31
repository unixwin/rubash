a=('' 'a*' 'a:a')
n=2
x='Az ab'
for i in "${a[$((5))%3]}" $(($((n & 3)) & 3)) ${x: $((${u:-4} & 3)):2}; do printf '<%s>\n' "$i"; done
