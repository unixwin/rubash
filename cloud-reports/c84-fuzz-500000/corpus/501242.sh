x='aba'
set -- A 'ab c' a
n=3
shopt -s globstar
g='[!x]*'
printf '[%s]' $(cat <(printf '[%s]' "${x}" "$((($((${#@} % 3)) > (${#x} * n)) & 3))" d/**/${u:-{a,b}*}.?xt)) "${x}" d/$g
