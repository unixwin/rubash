shopt -s globstar
g='a?'
a=('a b' '' aba)
set -- a bb aba
s=$(printf '%s:' d/**/$(printf %s "$g").* "${a[@]#*a}" $*)
printf '%s\n' "${s//a/_}"
