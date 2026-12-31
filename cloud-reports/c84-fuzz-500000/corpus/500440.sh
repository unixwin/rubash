a=('a b' '' aba)
shopt -s nocaseglob
n=1
set -- '' 'a*' 'x y'
cat <(cat <(printf '%s\n' "$(printf '<%s>\n' "${#a[1]}" d/*/z?.?xt)" "$(((n < ${#@})))"))
