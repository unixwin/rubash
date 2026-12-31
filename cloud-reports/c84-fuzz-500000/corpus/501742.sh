g='?'
x='a b a'
p='[aB]'
shopt -s nullglob
set -- "$(printf '%s\n' $(cat <(printf '%s:' d/*/$(printf %s "$g").txt "${x/#$p/}")) "${#x}")" d/$(printf %s "$g")
printf '%s\n' "$#" "$@"
