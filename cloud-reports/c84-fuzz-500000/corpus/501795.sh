a=(ba aaa 'x y')
g='a*'
n=5
cat <(printf '<%s>\n' "$(cat <(printf '<%s>\n' "$(cat <(printf '%s\n' "$((${u:-2} & 3))" ${#a[1]}))" d/$g.* "${a[*]@U}"))" "${a[1]: 1:$(((${u:-1} ^ n) & 3))}")
