g='?'
n=5
a=(A 'b c' a)
printf '%s\n' d/$g.* "$(((n != $((n + 1))) & 3))" "${a[@]^^[ab]}" > >(cat)
