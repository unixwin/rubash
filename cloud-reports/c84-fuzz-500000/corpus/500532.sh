shopt -s nocaseglob
x='a b a'
a=('a b' '' aba)
s=$(printf '[%s]' "${v:-$(cat <(printf '[%s]' d/{a,b}** ${x//[ab]/$(($(printf %s $((${u:-4} + 1))) % 3))}))}" "${a[*]##[aA]?}")
printf '%s\n' "${s//a/_}"
