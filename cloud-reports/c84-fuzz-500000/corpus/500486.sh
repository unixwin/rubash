x='a b a'
p='?'
r=x
a=('' 'a*' 'a:a')
g='[ab]?'
cat <(printf '%s:' a"${x/%$p/X}":$# "${!r}" $((${#a[0]} - ${u:-1}))) <(printf '%s\n' d/$(printf %s "$g").txt $(($(($(printf %s $((4 & 3))) & 3)))) d/*/${u:-{a,b}*}.*)
