g='a?'
set -- a bb aba
printf '<%s>\n' $(printf '%s\n' "${v:-d/$g}" d/$(printf %s "$g")) "$((4))" ${@//a/B} >&2
