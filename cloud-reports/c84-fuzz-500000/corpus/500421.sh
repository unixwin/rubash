shopt -s nullglob
shopt -s nocaseglob
shopt -s globstar
g='z*'
a=('a b' '' aba)
n=3
printf '<%s>\n' d/.** d/*/.** d/**/$g.* $((${#a[0]} - (n + ${#a[0]})))
