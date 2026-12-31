set -- 'a b' '' ba
x='a:b:c'
r=x
b=("$(printf '%s:' "$(cat <(printf '%s:' "$(($(($(printf %s $((4))) + 1)) + 1))" "${2:-x}"))" ${!r})" "${!r}")
printf '%s\n' "${#b[@]}" "${b[@]}"
