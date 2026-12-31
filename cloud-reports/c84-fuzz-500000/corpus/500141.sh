shopt -s dotglob
x='a  B'
n=4
set -- 'a b' '' ba
a=('' 'a*' 'a:a')
for i in d/?$((${#x} % 2 + 1))* d/a*$(((n & ${#@}) % 2 + 1)) "${a[$((n & 3))%3]}"; do printf '<%s>\n' "$i"; done
