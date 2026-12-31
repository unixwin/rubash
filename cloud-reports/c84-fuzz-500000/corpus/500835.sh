shopt -s globstar
shopt -s nullglob
a=('a b' '' aba)
cat <(printf '%s:' pred/**/${u:-[!b]*}.*R $((${u:-$((5 * 2))}))) <(printf '%s:' d/${u:-?[12]}.* "${a[@]//a/<&>}")
