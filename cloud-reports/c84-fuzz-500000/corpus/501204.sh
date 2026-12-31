x='a  B'
set -- a bb aba
n=5
cat <(printf '[%s]' ${x/%?/} "${x//?/${n:-Z}}" $((${#@} - n)))
