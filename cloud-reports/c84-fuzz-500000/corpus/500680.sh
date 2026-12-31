set -- a bb aba
shopt -s nocaseglob
g='[ab]?'
x='abBA'
n=4
a=('' 'a*' 'a:a')
printf '<%s>\n' $(printf '%s\n' "${w:=$((${#@} % 3))}" d/$(printf %s "$g").* "${x//[ab]/$((${#@} * 2))}") "$(($(printf %s $(((n > n))))))" "${a[@]/?/$((n))}" > >(cat)
