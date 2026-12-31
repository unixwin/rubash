x='aba'
set -- A 'ab c' a
set -- "${x^a}" "${x: $((${#@} + 1)):2}"
printf '%s\n' "$#" "$@"
