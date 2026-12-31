set -- a bb aba
x='a  B'
n=1
printf '%s:' ${w:=${v:-${2:-x}}} ${x//?/} "${x: $(((${#x} == n) + 1)):1}"
