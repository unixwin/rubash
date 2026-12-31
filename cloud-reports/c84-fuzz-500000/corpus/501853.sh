shopt -s dotglob
x='a/a.b'
r=x
n=2
cat <(printf '<%s>\n' "$(printf '%s\n' d/*/${u:-*}.?xt "${!r}" > >(cat))" $((((n?n:${u:-5}) - ${u:-$((n & 3))}) & 3)))
