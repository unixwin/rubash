g='a?'
x='abBA'
r=x
cat <(printf '%s:' "$((0 * 2))" d/$(printf %s "$g").* ${!r})
