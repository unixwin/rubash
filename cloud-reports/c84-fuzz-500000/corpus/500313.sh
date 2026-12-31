set -- a bb aba
n=2
x='a  B'
r=x
printf '<%s>\n' ${2:-x} "$((n))" ${!r} > >(cat)
