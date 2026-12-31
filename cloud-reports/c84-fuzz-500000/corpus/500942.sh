set -- a bb aba
x='abBA'
n=3
printf '<%s>\n' $@ "$(($(printf %s $((${#@} + 1))) & 3))" "${x: $(($(printf %s $((n % 3))) % 3)):2}"
