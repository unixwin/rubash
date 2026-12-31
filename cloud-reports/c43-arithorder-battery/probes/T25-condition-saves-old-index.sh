i=0 a=(5 1 6)
v=$(( (slot=i++) ? a[++i] : (a[slot]+=a[i]) ))
printf 'v=%s i=%s slot=%s a[0]=%s a[1]=%s a[2]=%s\n' "${v}" "${i}" "${slot}" "${a[0]}" "${a[1]}" "${a[2]}"
