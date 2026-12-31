i=0 a=(5 9 3) step='++i' pos=step
v=$(( a[pos]+=a[pos] ))
printf 'v=%s i=%s a[0]=%s a[1]=%s a[2]=%s\n' "${v}" "${i}" "${a[0]}" "${a[1]}" "${a[2]}"
