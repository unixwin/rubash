shopt -s dotglob
x='abBA'
r=x
s=$(printf '%s:' d/*/{a,b}* "${!r}" ${x: $(((${u:-3} < ${u:-1}) + 1)):1})
printf '%s\n' "${s//a/_}"
