shopt -s globstar
x='a  B'
n=2
set -- A 'ab c' a
a=('a b' '' aba)
cat <(printf '%s\n' d/**/a*$(((${#x} * 1) % 2 + 1)).txt "$((((n - ${#@}) - ${u:-$((n % 3))}) * 2))" ${a[*]%[aA]?})
