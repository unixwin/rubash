n=3
x='Az ab'
cat <(printf '%s:' $(((${u:-$((n * 2))} < ${#x}))) "${x/[ab]/X}")
