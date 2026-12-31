a=('' 'a*' 'a:a')
x='a b a'
shopt -s nullglob
g='a?'
cat <(cat <(printf '[%s]' "$(printf '<%s>\n' $(printf '%s:' "${a[@]#a*}" ${x/%?/<&>}) "${a[@]##a*}")" d/$g.txt))
