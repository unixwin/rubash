n=1
x='a b a'
printf '<%s>\n' "$(((n == ${u:-3})))" "${x/[ab]/X}"
