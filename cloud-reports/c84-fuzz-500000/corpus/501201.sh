x='a*b?'
a=(A 'b c' a)
s=$(printf '%s\n' ${w:=${x%%*a}} "${a[@]}")
printf '%s\n' "${s//a/_}"
