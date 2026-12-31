x='Az ab'
r=x
n=2
set -- A 'ab c' a
cat <(printf '[%s]' ${w:=${!r}} "$((n & 3))") <(printf '<%s>\n' $((${u:-5} & 3)) $(((3 | $((${#@} % 3))))) ${x: 1:2})
