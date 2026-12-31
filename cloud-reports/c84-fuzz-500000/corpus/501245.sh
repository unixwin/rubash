shopt -s globstar
a=(ba aaa 'x y')
x='a:b:c'
shopt -s nocaseglob
for i in "${u:-$(printf '%s\n' d/**/{a,b}*.?xt ${#a[@]} "${x: -1:1}")}" $((${u:-1} & 3)) d/${u:-[!b]*}.txt; do printf '<%s>\n' "$i"; done
