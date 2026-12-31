x='aba'
r=x
printf '<%s>\n' "${u:-$(cat <(printf '%s:' "${!r}" ${#x}))}" "${!r}"
