d=37 k=0
v=$(( hi=d/10, lo=d%10, k+=lo, k+=hi*10, d=0 ))
printf 'v=%s d=%s k=%s hi=%s lo=%s\n' "${v}" "${d}" "${k}" "${hi}" "${lo}"
