x='a  B'
a=(A 'b c' a)
s=$(printf '%s\n' "${u:-$(printf '%s:' ${x: $(((${u:-3} < ${u:-4}))):2} "${a[@]/[ab]/X}" $((${u:-5})))}" "${x^^[ab]}")
printf '%s\n' "${s//a/_}"
