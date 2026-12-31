shopt -s nocaseglob
g='?'
a=(ba aaa 'x y')
n=3
p='?'
x='a/a.b'
printf '<%s>\n' $(cat <(printf '<%s>\n' "$((3 + 1))" d/$g.?xt "${a[@]^^}") <(printf '[%s]' "$(((${u:-$((${#a[*]} + 1))} & n)))" "${a[*]/$p/<&>}" ${a[@]//$p/${n:-Z}})) "${x: $(((${u:-4}?${u:-3}:5) * 2)):$(((n | ${#a[*]}) * 2))}" > >(cat)
