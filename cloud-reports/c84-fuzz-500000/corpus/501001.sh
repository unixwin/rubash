shopt -s nullglob
a=(ba aaa 'x y')
cat < <(printf '%s\n' d/*/a*$(($(printf %s $((1 & 3))) % 2 + 1)) d/${u:-[!b]*}.txt ${a[*]/%?/$((${u:-5}))})
