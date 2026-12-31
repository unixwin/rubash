m=3 k=0 op='m<<=++k' chain=op
v=$(( chain ^ chain ))
printf 'v=%s m=%s k=%s op=%s chain=%s\n' "${v}" "${m}" "${k}" "${op}" "${chain}"
