n=1
x='a:b:c'
g='[!x]*'
printf '[%s]' $(printf '<%s>\n' "${v:-$(cat <(printf '%s\n' "$((n + 1))" ${x@Q} d/?[12]))}" d/$g* d/${u:-a*}.txt > >(cat)) "${x}" >&2
