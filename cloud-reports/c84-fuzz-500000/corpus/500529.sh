n=2
s=$(printf '<%s>\n' "${v:-$(($(printf %s $((n & 3))) + 1))}" d/*/${u:-a*}.?xt)
printf '%s\n' "${s//a/_}"
