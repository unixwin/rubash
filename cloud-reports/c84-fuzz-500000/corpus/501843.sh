g='a?'
x='a:b:c'
set -- 'a b' '' ba
printf '[%s]' ${v:-$(printf '%s\n' "$(cat <(printf '%s\n' d/$g.?xt ${x/a/${n:-Z}} d/$g*))" "$((((${u:-4}?2:${#@}) * $(printf %s $((${u:-4})))) + 1))")} $(($(($((4 % 3)) % 3)) & 3)) "${x^^}"
