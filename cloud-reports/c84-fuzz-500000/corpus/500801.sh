x='a:b:c'
n=3
g='*'
printf '[%s]' $(cat <(printf '<%s>\n' $((${#x} * 2)) $((((${#x} | n) == n) % 3)) d/$(printf %s "$g").?xt)) "$((($(printf %s $((4 & 3))) - $((n * 2)))))" d/*/$g* >&2
