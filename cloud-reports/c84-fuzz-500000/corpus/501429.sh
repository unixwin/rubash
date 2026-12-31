shopt -s nocaseglob
a=('a b' '' aba)
for i in d/${u:-a' '*}.?xt "$(($(printf %s $(($(printf %s $((${#a[0]} & 3))) & 3))) * 2))" "${a[@]//[ab]/}"; do printf '<%s>\n' "$i"; done
