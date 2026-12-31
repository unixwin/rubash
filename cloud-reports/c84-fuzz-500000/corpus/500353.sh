x='Az ab'
r=x
set -- a bb aba
a=(A 'b c' a)
p='?'
set -- "$(cat < <(printf '%s\n' "$(cat <(printf '[%s]' ${!r} $@))" "$((${u:-$((0 + 1))} % 3))" ${a[@]%%*a}))" "${x/%$p/$(((5 + ${#a[0]}) + 1))}" "${x^^}"
printf '%s\n' "$#" "$@"
