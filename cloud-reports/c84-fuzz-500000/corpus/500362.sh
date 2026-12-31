g='[!x]*'
set -- a bb aba
printf '%s:' $(printf '<%s>\n' "$((($(printf %s $((${u:-3} * 2)))?3:0) & 3))" d/$(printf %s "$g").?xt) $@
