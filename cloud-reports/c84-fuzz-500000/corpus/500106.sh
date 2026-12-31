set -- '' 'a*' 'x y'
x=''
for i in "$*" "$(($((${#x} & 3))))" d/*/[ab]$(((${#x} + 2) % 2 + 1)).?xt; do printf '<%s>\n' "$i"; done
