a=(ba aaa 'x y')
set -- '' 'a*' 'x y'
x='a/a.b'
cat <(printf '%s\n' "$(cat <(cat <(printf '%s\n' $(printf '<%s>\n' ${a[$((${u:-$((${u:-1}))} & 3))%3]} ${2:-x} "${a[@]/a/X}") "$(((5 > $(printf %s $((${#a[1]} + 1)))) + 1))")))" "${#x}") <(printf '%s:' ${a[*]/#?/<&>} ${a[@]#[aA]?})
