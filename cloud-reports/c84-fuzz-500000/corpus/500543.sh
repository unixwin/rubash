a=('a b' '' aba)
shopt -s dotglob
x='a  B'
shopt -s globstar
printf '%s:' $(printf '<%s>\n' "${a[*]%%[aA]?}" d/*/?[12]* d/?$(((${#x} | ${u:-4}) % 2 + 1))) d/**/?[12] "${a[@]/[ab]/X}"
