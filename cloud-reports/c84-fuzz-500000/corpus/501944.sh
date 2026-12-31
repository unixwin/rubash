x='a/a.b'
r=x
a=('' 'a*' 'a:a')
n=1
cat < <(printf '<%s>\n' "${!r}" "${a[$(($(printf %s $((${u:-4} + 1)))))%3]}" $(($(printf %s $(((n & ${#a[0]}) % 3))) & 3)))
