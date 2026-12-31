set -- a bb aba
printf '<%s>\n' "$((${u:-$(($(printf %s $((3 % 3)))))} * 2))" "${#@}"
