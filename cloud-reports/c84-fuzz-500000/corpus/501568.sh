set -- 'a b' '' ba
shopt -s dotglob
g='?'
printf '[%s]' ${v:-${@//a/B}} "$(((${u:-1} != 5) & 3))" d/$g.?xt >&2
