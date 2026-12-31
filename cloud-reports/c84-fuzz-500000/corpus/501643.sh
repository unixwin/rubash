a=('a b' '' aba)
shopt -s globstar
g='[ab]?'
x=''
r=x
cat <(printf '%s\n' $(cat <(printf '%s\n' "${a[*]%%a*}" d/**/$g "${x//?/<&>}")) "${!r}")
