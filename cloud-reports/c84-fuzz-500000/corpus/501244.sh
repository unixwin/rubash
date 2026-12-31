x='aba'
r=x
a=(A 'b c' a)
n=3
cat <(printf '<%s>\n' "$(cat <(printf '<%s>\n' "${!r}" ${x//?/} ${a[*]: $((n + 1)):1}))" "${a[1]^^}")
