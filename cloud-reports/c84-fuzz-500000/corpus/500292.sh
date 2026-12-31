x='a/a.b'
r=x
g='[!x]*'
shopt -s nullglob
n=4
cat <(cat <(printf '%s:' "${v:-${v:-${!r}}}" d/$(printf %s "$g").* d/[ab]$(((${u:-5}?${u:-5}:n) % 2 + 1)).*))
