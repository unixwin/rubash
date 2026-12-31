x='a/a.b'
shopt -s nullglob
g='?'
set -- a bb aba
shopt -s nocaseglob
r=x
a=('a b' '' aba)
printf '[%s]' $(cat <(printf '[%s]' "${x:-d/$g*}" "${x/#?/$(($(printf %s $((${#@} + 1))) + 1))}") <(printf '[%s]' d/*/$(printf %s "$g").?xt "${!r}" "${@//a/B}")) "${a[$(($((${#@} + 1)) % 3))%3]}"
