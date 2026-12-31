x='abBA'
r=x
shopt -s nocaseglob
g='a?'
set -- 'a b' '' ba
cat <(printf '%s:' ${!r} d/$g* $((${#@} * ${u:-4})))
