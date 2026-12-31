set -- 'a b' '' ba
n=2
x='Az ab'
s=$(printf '<%s>\n' $(printf '%s:' "$(($(($((${#@} % 3)) + 1)) * 2))" "$*" $(($(printf %s $(((n * ${#@}) & 3))) % 3))) "${x/%[ab]/}")
printf '%s\n' "${s//a/_}"
