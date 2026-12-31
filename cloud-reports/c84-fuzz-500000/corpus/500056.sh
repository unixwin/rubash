g='a*'
set -- a bb aba
x='a*b?'
n=4
cat <(printf '[%s]' d/$g "${#@}" $((${#x} * n)))
