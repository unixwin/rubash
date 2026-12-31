x='a b a'
r=x
n=5
cat < <(printf '<%s>\n' "${!r}" "${!r}" $((${#x} + n)))
