a=('a b' '' aba)
n=5
shopt -s nocaseglob
set -- a bb aba
s=$(printf '%s:' "${u:-$(printf '<%s>\n' "${a[*]: -1:1}" $(((${u:-$((n * 2))} < $(printf %s $((n % 3)))) * 2)) d/[ab]?.txt)}" "$((((4 | ${#a[@]}) & (${u:-2}?3:${#@})) & 3))")
printf '%s\n' "${s//a/_}"
