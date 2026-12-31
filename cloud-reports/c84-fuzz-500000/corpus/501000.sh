a=(A 'b c' a)
p='a'
shopt -s nocaseglob
g='*'
set -- A 'ab c' a
cat <(printf '%s\n' "$(cat <(printf '[%s]' "${a[@]##$p}" d/*/a**) <(printf '%s:' d/*/$(printf %s "$g") d/*/a*.*))" "$@")
