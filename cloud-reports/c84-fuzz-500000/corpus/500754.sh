shopt -s nullglob
g='[!x]*'
printf '%s\n' d/$(printf %s "$g").txt d/$g* >&2
