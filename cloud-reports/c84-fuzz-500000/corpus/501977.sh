set -- '' 'a*' 'x y'
shopt -s nocaseglob
g='*'
printf '%s:' "$(printf '%s\n' "$@" d/${u:-a*}.?xt d/*/$(printf %s "$g"))" "${@//a/B}"
