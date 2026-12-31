shopt -s nocaseglob
a=(A 'b c' a)
p='*a'
n=3
printf '%s\n' "${u-d/a*$((${u:-5} % 2 + 1)).*}" ${a[*]/#$p/$((n))}
