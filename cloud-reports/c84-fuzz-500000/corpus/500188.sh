x='a b a'
n=2
shopt -s nocaseglob
a=(ba aaa 'x y')
s=$(printf '<%s>\n' "${x:+$(cat < <(printf '[%s]' $((n)) ${x: $((${u:-4} % 3)):1} d/a*$((${u:-$((2 + 1))} % 2 + 1))))}" "${a[1]^a}")
printf '%s\n' "${s//a/_}"
