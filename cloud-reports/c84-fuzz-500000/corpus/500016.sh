x='abBA'
set -- 'a b' '' ba
shopt -s nocaseglob
g='a?'
a=(ba aaa 'x y')
n=5
s=$(printf '%s\n' $(cat <(printf '%s\n' "$(printf '%s:' "${x:-$((((${#@}?${u:-3}:${#x})?${#@}:2) & 3))}" d/*/$(printf %s "$g").?xt ${a[$((${u:-4} * 2))%3]} > >(cat))" "$((n & 3))" ${a[1]/%[ab]/X})) $((${u:-$(((${u:-4} == 3) % 3))} & 3)))
printf '%s\n' "${s//a/_}"
