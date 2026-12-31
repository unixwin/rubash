n=5
a=('' 'a*' 'a:a')
x='a  B'
cat <(printf '<%s>\n' "$(($(printf %s $((n))) & 3))" "${#a[0]}") <(printf '[%s]' "$((${u:-$(($(printf %s $((${#x} & 3))) * 2))} + 1))" ${x##a*})
