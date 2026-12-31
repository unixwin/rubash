shopt -s nullglob
g='?'
a=(A 'b c' a)
printf '%s\n' ${v:-d/*/${u:-a' '*}*} d/$g* ${a[*]//a/$((${u:-1} * 2))} > >(cat)
