x='a  B'
r=x
s=$(printf '%s:' "${x,,}" "${!r}" "${!r}")
printf '%s\n' "${s//a/_}"
