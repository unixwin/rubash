a=(A 'b c' a)
shopt -s nullglob
g='a?'
printf '<%s>\n' "$(($(printf %s $(((${#a[*]} < ${#a[@]})))) * 2))" d/$g.txt d/z?*
