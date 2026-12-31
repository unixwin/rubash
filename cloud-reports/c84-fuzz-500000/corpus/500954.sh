x='abBA'
n=3
printf '%s\n' ${x/%?/$(((3 != n) + 1))} $(((n | $(printf %s $((n * 2)))) & 3))
