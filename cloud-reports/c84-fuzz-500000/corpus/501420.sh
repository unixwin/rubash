x='a  B'
r=x
set -- a bb aba
a=('' 'a*' 'a:a')
n=3
cat < <(printf '%s\n' "${x^^}" "${!r}" ${x^^[ab]} $((${#@} - (${#a[1]} + n))))
