x='Az ab'
r=x
n=4
s=$(printf '%s:' "$(cat < <(printf '<%s>\n' "$(printf '%s\n' "${x@U}" "${!r}")" "${!r}" "${x: 1:$((n * 2))}"))" ${!r} "$(($(($((n)) + 1)) + 1))")
printf '%s\n' "${s//a/_}"
