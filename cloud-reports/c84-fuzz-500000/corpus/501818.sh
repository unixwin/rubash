x='aba'
set -- a bb aba
shopt -s nocaseglob
a=('a b' '' aba)
cat <(printf '[%s]' ${x:+${@:1:2}} d/?[12].* $((${#x} * $((${u:-2}))))) <(printf '%s\n' "${a[@]/#[ab]/<&>}" "${x//?/}")
