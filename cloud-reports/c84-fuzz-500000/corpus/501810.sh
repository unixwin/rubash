x='aba'
r=x
cat <(printf '[%s]' $(cat <(printf '<%s>\n' "${x^a}" "$(((1?${u:-5}:1) & 3))")) "${!r}")
