n=9 dest=0 op='dest=n--' ref=op
v=$(( ref+dest+n ))
printf 'v=%s n=%s dest=%s op=%s ref=%s\n' "${v}" "${n}" "${dest}" "${op}" "${ref}"
