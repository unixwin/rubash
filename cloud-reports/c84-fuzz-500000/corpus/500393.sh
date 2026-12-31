x='a b a'
g='[ab]?'
r=x
cat <(printf '%s\n' ${x: $((${u:-1} * 2)):2} d/*/$(printf %s "$g")* "${!r}")
