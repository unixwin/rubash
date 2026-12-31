n=3
a=('' 'a*' 'a:a')
set -- '' 'a*' 'x y'
shopt -s nocaseglob
cat <(printf '[%s]' "$((((n?n:n) != (${#a[@]} != ${#@})) + 1))" ${a[@]/%a/<&>}) <(printf '<%s>\n' d/.*.?xt "${a[@]/a/X}")
