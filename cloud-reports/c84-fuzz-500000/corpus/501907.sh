x='aba'
g='a?'
shopt -s nullglob
a=(A 'b c' a)
printf '%s\n' ${u:-$(printf '%s:' "${x/[ab]/}" d/$(printf %s "$g")* > >(cat))} d/*/${u:-a' '*}.* ${a[1]} >&2
