n=1
shopt -s nocaseglob
g='a?'
cat < <(printf '%s\n' "$((n % 3))" d/$(printf %s "$g").?xt)
