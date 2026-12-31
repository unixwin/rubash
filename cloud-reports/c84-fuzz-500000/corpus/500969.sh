set -- a bb aba
x='a/a.b'
r=x
n=5
cat < <(printf '<%s>\n' "${v:-${#@}}" "${!r}" $((${#@} + (n + ${#@}))))
