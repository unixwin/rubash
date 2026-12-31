set -- 'a b' '' ba
shopt -s nocaseglob
g='?'
x='a*b?'
p='a'
shopt -s globstar
cat < <(printf '%s:' "$(printf '%s:' ${v:-${@:1:2}} d/$g)" "${x##$p}" d/**/a**)
