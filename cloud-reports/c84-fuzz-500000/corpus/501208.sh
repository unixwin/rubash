a=('a b' '' aba)
n=3
shopt -s nocaseglob
g='[!x]*'
shopt -s nullglob
printf '[%s]' "$((($((${#a[*]} + 1)) > $(printf %s $((n * 2)))) * 2))" d/$(printf %s "$g").txt d/z? >&2
