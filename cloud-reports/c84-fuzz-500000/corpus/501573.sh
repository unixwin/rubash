a=('' 'a*' 'a:a')
shopt -s globstar
x='Az ab'
r=x
for i in d/?$(((0 > ${#a[0]}) % 2 + 1))* d/**/a** ${!r}; do printf '<%s>\n' "$i"; done
