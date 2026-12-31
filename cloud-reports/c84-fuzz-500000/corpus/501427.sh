x='abBA'
a=('a b' '' aba)
s=$(printf '%s:' ${x%%a*} ${a[@]: 1:$((${u:-3} + 1))})
printf '%s\n' "${s//a/_}"
