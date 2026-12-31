g='*'
a=('' 'a*' 'a:a')
x='a  B'
cat <(printf '%s\n' d/*/$(printf %s "$g") "${a[$((${#x} + 1))%3]}")
