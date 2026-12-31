shopt -s nocaseglob
n=4
a=('a b' '' aba)
s=$(printf '%s\n' d/[ab]$(((n == ${u:-2}) % 2 + 1)).* ${a[@]//a/${n:-Z}})
printf '%s\n' "${s//a/_}"
