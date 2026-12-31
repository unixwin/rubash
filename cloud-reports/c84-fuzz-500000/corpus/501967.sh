x='a b a'
r=x
a=('' 'a*' 'a:a')
g='[ab]?'
shopt -s nocaseglob
cat <(printf '<%s>\n' "$(printf '%s:' $(printf '%s\n' a${x}R "${!r}" "${x##*a}") "${a[@]}")" "$((($(printf %s $((3)))?2:${u:-4}) * 2))" d/*/$g.?xt) <(printf '%s:' "${!r}" d/$g*)
