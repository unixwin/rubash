i=5 op='i++' aliasname=op
v=$(( aliasname*10+i ))
printf 'v=%s i=%s op=%s aliasname=%s\n' "${v}" "${i}" "${op}" "${aliasname}"
