n=1
x='Az ab'
cat <(cat <(printf '<%s>\n' "$((n & 3))" "${x@U}" "${x#[aA]?}"))
