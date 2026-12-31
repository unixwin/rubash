x='aba'
r=x
printf '%s\n' $(printf '<%s>\n' a"$((${u:-2} + 1))"_ ${!r}) "${x^^[ab]}"
