x='a  B'
set -- A 'ab c' a
printf '[%s]' "$(cat < <(printf '%s\n' "${x,,}" "${x@Q}"))" "$(($(printf %s $((${u:-3} + 1))) * 2))" "${#@}"
