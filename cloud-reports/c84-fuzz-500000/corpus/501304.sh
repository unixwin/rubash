a=('a b' '' aba)
x='aba'
cat < <(printf '%s:' ${a[1]:-$(printf '<%s>\n' ${x^a} "${x: -1:1}")} ${#a[@]})
