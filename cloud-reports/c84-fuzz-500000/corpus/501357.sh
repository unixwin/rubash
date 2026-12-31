x='a b a'
r=x
p='?b*'
for i in "$(cat <(printf '[%s]' ${x,,} ${!r} "${!r}"))" ${x/%$p/X}; do printf '<%s>\n' "$i"; done
