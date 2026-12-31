x='a/a.b'
a=(A 'b c' a)
g='a?'
s=$(printf '%s\n' "$(printf '%s\n' "$(cat <(printf '%s\n' ${#x} "$(($(printf %s $((${u:-$((${#x} & 3))} * 2))) + 1))" "${a[$((${#a[*]} * 2))%3]}"))" ${a[@]})" d/$(printf %s "$g").?xt "${a[*]//[ab]/<&>}")
printf '%s\n' "${s//a/_}"
