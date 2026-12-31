set -- a bb aba
shopt -s nocaseglob
cat <(printf '%s:' "${@:1:2}" d/*/[ab]$((3 % 2 + 1)).?xt)
