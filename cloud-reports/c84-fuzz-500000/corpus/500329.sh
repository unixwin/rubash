x='a/a.b'
g='?'
cat <(printf '%s:' ${x//a/} d/$(printf %s "$g") $((${u:-1} % 3)))
