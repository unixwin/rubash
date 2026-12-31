x='Az ab'
n=5
printf '%s\n' "${x: 1:2}" "$((n & 3))"
