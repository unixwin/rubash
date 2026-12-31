g='z*'
x='Az ab'
s=$(printf '[%s]' d/$(printf %s "$g")* "${#x}")
printf '%s\n' "${s//a/_}"
