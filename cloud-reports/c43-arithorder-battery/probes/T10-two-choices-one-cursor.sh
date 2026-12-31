p=0 hits=0
v=$(( (p++ ? hits++ : --hits) + (p++ ? ++hits : hits--) ))
printf 'v=%s p=%s hits=%s\n' "${v}" "${p}" "${hits}"
