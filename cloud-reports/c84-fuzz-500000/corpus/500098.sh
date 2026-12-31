set -- 'a b' '' ba
n=2
x=''
printf '<%s>\n' pre"$(cat <(printf '%s:' "${#@}" $(($(printf %s $((n % 3))) & 3)) "${x%a*}"))"R ${x/#?/$((0))}
