x='a  B'
cat <(printf '<%s>\n' "$((4 + 1))" "${x@Q}" "${#x}")
