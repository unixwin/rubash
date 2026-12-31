g='[!x]*'
shopt -s nocaseglob
n=3
set -- 'a b' '' ba
printf '[%s]' d/$(printf %s "$g").?xt d/$g* $((((n > ${#@}) < $((${u:-1} + 1))) & 3)) >&2
