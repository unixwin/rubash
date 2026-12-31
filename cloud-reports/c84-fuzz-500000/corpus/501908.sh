x=''
n=4
r=x
for i in "${v:-$(cat < <(printf '<%s>\n' "${x:+$((n))}" "${x//?/<&>}"))}" "${!r}"; do printf '<%s>\n' "$i"; done
