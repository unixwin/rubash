shopt -s nocaseglob
g='[!x]*'
x='a/a.b'
n=3
printf '%s\n' d/$g.?xt "${x^^[ab]}" "$(((${u:-5}?4:n) & 3))" >&2
