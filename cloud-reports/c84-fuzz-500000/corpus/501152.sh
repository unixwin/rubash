x='Az ab'
r=x
cat <(printf '%s:' "$(($((${u:-3} % 3)) % 3))" "${!r}" "${x}")
