x='aba'
r=x
for i in $(printf '<%s>\n' ${!r} "${x/[ab]/X}") ${x/[ab]/} "${x}"; do printf '<%s>\n' "$i"; done
