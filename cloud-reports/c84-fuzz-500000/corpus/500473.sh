x='a:b:c'
s=$(printf '[%s]' "${x:+ad/*/${u:-z?}_}" "${x: 1:2}")
printf '%s\n' "${s//a/_}"
