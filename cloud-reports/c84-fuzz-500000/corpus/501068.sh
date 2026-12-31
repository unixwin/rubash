shopt -s nullglob
a=(A 'b c' a)
x='a/a.b'
cat <(cat <(printf '<%s>\n' d/?$(((3 > ${#a[@]}) % 2 + 1)).?xt "${x}"))
