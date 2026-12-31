shopt -s globstar
g='[ab]?'
x='a  B'
a=('' 'a*' 'a:a')
n=3
cat <(printf '[%s]' $(printf '[%s]' d/**/$g.txt d/*/${u:-{a,b}*} "${x: -1:$(((${#a[0]}?${u:-3}:n) & 3))}") $(((${#x} | ${u:-3}) + 1)) ${a[@]/#?/$(((${#a[*]} * 1)))})
