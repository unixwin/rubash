n=3
set -- A 'ab c' a
shopt -s nocaseglob
b=("${v:-$((($(printf %s $((n + 1))) != ${#@}) % 3))}" d/*/[ab]$(($(printf %s $((n + 1))) % 2 + 1)).?xt)
printf '%s\n' "${#b[@]}" "${b[@]}"
