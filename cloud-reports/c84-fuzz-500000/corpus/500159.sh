x='a/a.b'
r=x
n=4
a=('' 'a*' 'a:a')
shopt -s globstar
shopt -s nocaseglob
g='[ab]?'
cat <(printf '[%s]' "$(printf '[%s]' ${!r} $(((3?n:${#a[1]}) + 1)) "${a[1]/a/${n:-Z}}")" "${#a[*]}" "${a[1]#a*}") <(printf '[%s]' d/**/${u:-?[12]} d/$g*)
