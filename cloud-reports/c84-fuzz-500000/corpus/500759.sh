shopt -s nocaseglob
a=('a b' '' aba)
set -- 'a b' '' ba
n=1
for i in d/*/?[12]* "${a[@]//?/}" "${2:-x}" $((${#a[*]} * (n | ${#a[0]}))); do printf '<%s>\n' "$i"; done
