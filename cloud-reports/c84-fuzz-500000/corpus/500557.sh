n=5
shopt -s nullglob
a=(A 'b c' a)
printf '%s\n' "${v:-a$(((n == ${u:-1}) + 1)):$#}" d/[ab]$(((4 < ${#a[*]}) % 2 + 1)).* d/${u:-?[12]}.txt
