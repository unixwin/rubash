x='a:b:c'
r=x
s=$(printf '%s\n' $((${#x} * 2)) "${!r}")
printf '%s\n' "${s//a/_}"
