set -- a bb aba
x='a*b?'
p='a'
n=3
printf '%s\n' "$(cat <(printf '<%s>\n' "${#@}" "${x##$p}" "${#@}") <(printf '%s\n' "$*" $((((n - ${#@}) != $(printf %s $((n * 2)))) * 2))))" "${@//a/B}"
