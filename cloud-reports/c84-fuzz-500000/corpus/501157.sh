x='a b a'
n=3
set -- a bb aba
cat < <(printf '%s:' ${v:-$(printf '%s:' "${x: 1:$((n))}" "${@:1:2}" ${x: -1:1})} "$(((n > $((3 * 2))) * 2))")
