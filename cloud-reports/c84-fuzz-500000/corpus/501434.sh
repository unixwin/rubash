shopt -s globstar
g='a?'
x='abBA'
set -- a bb aba
shopt -s nocaseglob
set -- "${v:-${w:=d/**/$g}}" ${x/#?/$(($(printf %s $((${#@}))) & 3))} d/a' '**
printf '%s\n' "$#" "$@"
