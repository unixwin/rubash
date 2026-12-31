x='a*b?'
cat <(cat <(printf '%s:' "${x@Q}" "$((${u:-3} & 3))" "${x: 1:1}"))
