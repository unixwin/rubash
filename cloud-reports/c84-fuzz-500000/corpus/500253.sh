x='abBA'
n=3
s=$(printf '<%s>\n' "${x#*a}" d/[ab]$(($((n + 1)) % 2 + 1))* "$((n + 1))")
printf '%s\n' "${s//a/_}"
