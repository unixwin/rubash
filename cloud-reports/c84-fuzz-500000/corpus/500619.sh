x='Az ab'
r=x
cat <(cat <(printf '%s:' ${!r} "$((${u:-1} * 2))" d/${u:-a*}.txt))
