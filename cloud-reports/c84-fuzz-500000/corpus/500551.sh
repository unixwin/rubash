set -- a bb aba
a=(A 'b c' a)
printf '<%s>\n' "$(cat <(printf '%s\n' ${@:1:2} "$((${#a[*]} & 3))" d/${u:-?[12]}.*))" "${#a[*]}" "${@: -2}" >&2
