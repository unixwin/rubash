set -- a bb aba
printf '%s:' ${2:-x} $(((1 * ${u:-$((4 & 3))}) * 2))
