a=('a b' '' aba)
g='[ab]?'
shopt -s nullglob
set -- $((${#a[@]} & 3)) d/*/$(printf %s "$g") d/.**
printf '%s\n' "$#" "$@"
