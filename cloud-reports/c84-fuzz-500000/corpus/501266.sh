set -- a bb aba
cat <(cat <(printf '<%s>\n' "$(($(printf %s $((${u:-$((1 * 2))} * 2))) * 2))" "$*"))
