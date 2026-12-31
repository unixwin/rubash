x='aba'
r=x
n=2
g='a*'
cat <(cat <(printf '%s\n' "${v:-$(printf '%s:' ${!r} "${x^^}")}" "$(($((n)) & 3))" d/$g*))
