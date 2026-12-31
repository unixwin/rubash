x=''
shopt -s nullglob
set -- A 'ab c' a
b=(pre"${x@U}"_ d/*/{a,b}* "${2:-x}" $((${#@} * (2 * ${#x}))))
printf '%s\n' "${#b[@]}" "${b[@]}"
