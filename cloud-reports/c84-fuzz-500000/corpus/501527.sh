shopt -s globstar
g='[ab]?'
set -- d/**/$g.?xt "$((4 * 2))" d/$(printf %s "$g").*
printf '%s\n' "$#" "$@"
