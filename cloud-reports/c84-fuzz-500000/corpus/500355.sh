x='aba'
g='?'
shopt -s nocaseglob
shopt -s dotglob
set -- 'a b' '' ba
a=('' 'a*' 'a:a')
p='a'
set -- "$(cat <(printf '%s\n' "$(cat <(printf '[%s]' "${x//a/${n:-Z}}" d/$(printf %s "$g")* d/${u:-*}.?xt))" d/$g.txt) <(printf '%s\n' ${#@} "$((((${#@}?4:0) == $((${#a[*]} & 3)))))" "${x/%$p/${n:-Z}}"))" "${#a[@]}"
printf '%s\n' "$#" "$@"
