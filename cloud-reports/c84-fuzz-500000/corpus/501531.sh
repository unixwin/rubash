x='a b a'
a=('' 'a*' 'a:a')
set -- '' 'a*' 'x y'
n=3
for i in "$(printf '[%s]' $((${u:-3} & 3)) ${#x})" "${a[$(((${#@} | n) + 1))%3]}" ${a[@]%%[aA]?}; do printf '<%s>\n' "$i"; done
