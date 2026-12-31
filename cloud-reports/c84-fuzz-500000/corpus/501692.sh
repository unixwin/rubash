x='a:b:c'
r=x
s=$(printf '%s:' $((3 + 1)) "${!r}" ${x/#?/})
printf '%s\n' "${s//a/_}"
