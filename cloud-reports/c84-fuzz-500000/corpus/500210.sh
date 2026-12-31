x='abBA'
r=x
a=('a b' '' aba)
g='?'
set -- "$(printf '%s\n' "$(cat <(printf '<%s>\n' ${w:=${!r}} "${!r}"))" "${#a[@]}" d/$(printf %s "$g").*)" ${#x} d/*/.*.*
printf '%s\n' "$#" "$@"
