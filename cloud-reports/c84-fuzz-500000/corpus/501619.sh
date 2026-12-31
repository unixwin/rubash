shopt -s nocaseglob
g='?'
a=(A 'b c' a)
set -- 'a b' '' ba
printf '%s:' "$(printf '%s:' "$(cat <(printf '[%s]' d/$g* "$(($(((2 < 0) + 1))))" "${a[1]/[ab]/${n:-Z}}"))" "$(((${u:-$((${u:-1} & 3))} + ${#a[1]})))")" "${#@}"
