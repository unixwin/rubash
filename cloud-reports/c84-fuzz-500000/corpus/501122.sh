set -- A 'ab c' a
shopt -s nullglob
g='*'
a=('' 'a*' 'a:a')
printf '<%s>\n' ${@: -2} d/$g* $* $((${#@} * (${#a[1]} > ${u:-2}))) >&2
