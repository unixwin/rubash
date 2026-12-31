n=2
x='a b a'
r=x
printf '<%s>\n' "$(((n < $(printf %s $((${u:-5} & 3)))) + 1))" "${!r}"
