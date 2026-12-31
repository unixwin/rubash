shopt -s dotglob
g='a?'
set -- A 'ab c' a
n=2
x='abBA'
set -- d/*/$(printf %s "$g").?xt ${2:-x} $((((${u:-2}?n:n)?n:${#x}) % 3))
printf '%s\n' "$#" "$@"
