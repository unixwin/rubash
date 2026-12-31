set -- a bb aba
n=2
x='abBA'
r=x
shopt -s nocaseglob
g='[!x]*'
set -- "$(printf '%s\n' $(($(printf %s $(((${#@} != n) % 3))) * 2)) "${!r}")" d/$g* ${x#a*}
printf '%s\n' "$#" "$@"
