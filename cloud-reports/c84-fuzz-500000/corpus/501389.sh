a=('a b' '' aba)
x='a  B'
n=4
g='a?'
shopt -s globstar
cat <(printf '%s:' "${w:=${a[@]^a}}" "${x,,}" $((${#x} * ${u:-$((n % 3))}))) <(printf '%s:' d/*/$g d/**/$(printf %s "$g").* ${x/[ab]/$(((5?n:${#x}) % 3))})
