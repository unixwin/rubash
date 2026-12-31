set -- a bb aba
for i in d/*/*.* $((${#@} + 1)); do printf '<%s>\n' "$i"; done
