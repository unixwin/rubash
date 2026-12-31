n=2
set -- a bb aba
b=(L$(cat <(printf '<%s>\n' $(($(printf %s $(($((n % 3)) & 3))) % 3)) $((5)))):$# "$((${#@} + 1))")
printf '%s\n' "${#b[@]}" "${b[@]}"
