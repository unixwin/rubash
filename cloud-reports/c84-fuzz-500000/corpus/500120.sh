g='a?'
x='abBA'
r=x
n=2
printf '%s\n' ${w:=$(printf '[%s]' d/*/${u:-a*}.txt d/$(printf %s "$g").txt)} ${!r} $(((n + n) + 1))
