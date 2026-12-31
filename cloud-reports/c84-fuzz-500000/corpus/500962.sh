n=3
shopt -s globstar
g='z*'
printf '%s\n' "$((n & 3))" $(((n?${u:-3}:n) % 3)) d/**/$g* >&2
