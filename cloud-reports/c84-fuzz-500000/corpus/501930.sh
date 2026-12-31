x='a  B'
shopt -s nocaseglob
n=1
p='*a'
printf '<%s>\n' $(printf '%s\n' "${x@Q}" d/*/?$(((${u:-5} == 4) % 2 + 1))* d/a*$(((1 | n) % 2 + 1))*) "${x/#$p/}" "${x##a*}"
