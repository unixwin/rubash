set -- '' 'a*' 'x y'
n=2
a=('' 'a*' 'a:a')
shopt -s globstar
g='[!x]*'
x='a:b:c'
cat <(printf '%s:' L$((((${#@}?n:${u:-2}) & ${#@}) & 3))_ "${a[*]%[aA]?}" d/**/$(printf %s "$g")) <(printf '<%s>\n' d/**/.* "$(((${u:-2} ^ (${#x} * 2))))")
