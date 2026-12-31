a=(ba aaa 'x y')
x='abBA'
n=5
r=x
s=$(printf '%s\n' pre"$(cat <(printf '%s:' "$((${u:-2}))" "$((${u:-$((${#a[*]} & 3))} & 3))"))"_ "$(((${#x} - $(printf %s $((n + 1))))))" "${!r}")
printf '%s\n' "${s//a/_}"
