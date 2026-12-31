a=('' 'a*' 'a:a')
n=2
set -- '' 'a*' 'x y'
g='[!x]*'
s=$(printf '<%s>\n' "${w:=${a[$(($(printf %s $((n)))))%3]}}" ${@//a/B} d/*/$(printf %s "$g")*)
printf '%s\n' "${s//a/_}"
