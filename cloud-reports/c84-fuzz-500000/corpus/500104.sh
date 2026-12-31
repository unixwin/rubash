x='a  B'
r=x
cat <(printf '%s\n' "$((1 & 3))" "${!r}" "${!r}")
