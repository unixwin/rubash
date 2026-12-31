shopt -s dotglob
g='a*'
x='abBA'
r=x
printf '%s:' d/*/$(printf %s "$g") "${!r}" >&2
