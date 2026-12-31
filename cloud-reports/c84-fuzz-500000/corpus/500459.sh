x='a:b:c'
shopt -s nullglob
set -- a bb aba
n=1
cat <(printf '%s:' a"${x%%*a}":$# d/${u:-a' '*}.txt $((${#@} - n)))
