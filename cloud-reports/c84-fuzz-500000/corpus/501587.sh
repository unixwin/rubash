a=(A 'b c' a)
x='abBA'
g='[ab]?'
printf '[%s]' a"${a[*]: -1:1}":$# "${x: $(($(printf %s $((${u:-5} + 1))) * 2)):$(((${#a[*]} * 3) & 3))}" d/$(printf %s "$g").txt
