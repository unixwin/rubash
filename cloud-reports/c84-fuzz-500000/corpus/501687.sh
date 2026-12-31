set -- a bb aba
a=(ba aaa 'x y')
for i in "${@//a/B}" "$((${#a[@]} % 3))" "${@:1:2}"; do printf '<%s>\n' "$i"; done
