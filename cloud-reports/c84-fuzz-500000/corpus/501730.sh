a=('' 'a*' 'a:a')
x='aba'
r=x
set -- a bb aba
printf '<%s>\n' "${w:=${a[1]/%a/${n:-Z}}}" "${!r}" $((${#@} * (1 & 4))) >&2
