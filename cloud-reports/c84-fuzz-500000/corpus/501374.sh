n=4
shopt -s nocaseglob
g='*'
x='a/a.b'
r=x
cat <(printf '<%s>\n' $(($(((n < 2) & 3)) * 2)) "$((${u:-$((n))} % 3))" d/$(printf %s "$g").?xt) <(printf '<%s>\n' ${!r} d/*/$(printf %s "$g").?xt "$((3 % 3))")
