n=5
x='a/a.b'
printf '%s\n' "$((${u:-$(((n < n)))} & 3))" "${x@Q}" > >(cat)
