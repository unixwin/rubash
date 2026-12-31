shopt -s nocaseglob
g='z*'
a=(ba aaa 'x y')
x='a/a.b'
set -- '' 'a*' 'x y'
cat < <(printf '%s:' "$(cat <(printf '%s\n' $(cat <(printf '%s\n' d/*/$g.txt "$((${u:-$(($(printf %s $((${#a[*]} + 1))) + 1))} % 3))")) "${a[$(($(printf %s $((${#a[0]})))))%3]}"))" ${x: $((${u:-$((${#@} + 1))} * 2)):$(((${u:-5}?${#a[0]}:1) + 1))})
