set -- a bb aba
a=(A 'b c' a)
shopt -s nocaseglob
s=$(printf '<%s>\n' "${@//a/B}" "${a[$(($(printf %s $((${#a[0]} % 3))) + 1))%3]}" d/[ab]?.*)
printf '%s\n' "${s//a/_}"
