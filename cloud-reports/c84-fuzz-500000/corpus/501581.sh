x='a b a'
r=x
a=('a b' '' aba)
n=1
for i in "$(cat <(printf '%s\n' "$(cat <(printf '<%s>\n' "${!r}" ${a[*]: $((${u:-3} + 1)):$(((n + n) + 1))} "${x: 1:2}"))" "${x/#?/}"))" ${x%%[aA]?} ${a[$(((1 == 0) % 3))%3]}; do printf '<%s>\n' "$i"; done
