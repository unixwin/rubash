shopt -s nullglob
g='*'
n=5
a=('a b' '' aba)
for i in d/$g.* $((($((n))?1:${#a[@]}) * 2)); do printf '<%s>\n' "$i"; done
