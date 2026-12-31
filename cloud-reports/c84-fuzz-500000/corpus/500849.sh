a=('a b' '' aba)
p='a'
shopt -s dotglob
g='[ab]?'
x=''
set -- A 'ab c' a
n=1
cat <(printf '%s:' ${a[@]/#$p/<&>} d/$g.* d/?[12].?xt $((${#x} + ${u:-5}))) <(printf '%s:' "$@" "${a[$(($(printf %s $((${#@} & 3))) + 1))%3]}" d/?$((n % 2 + 1)).txt)
