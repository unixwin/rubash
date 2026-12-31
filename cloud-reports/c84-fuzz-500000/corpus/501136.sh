n=1
a=(A 'b c' a)
g='a?'
x='aba'
s=$(printf '<%s>\n' "$(((${u:-$((n & 3))} == ${#a[*]}) * 2))" d/*/$g "${#x}")
printf '%s\n' "${s//a/_}"
