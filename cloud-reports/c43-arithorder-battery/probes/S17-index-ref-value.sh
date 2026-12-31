a=(2 5 8 11)
i=0 pos='i++'
v=$(( a[pos]++ + a[pos] ))
printf 'v=%s i=%s a[0]=%s a[1]=%s a[2]=%s a[3]=%s pos=%s\n' "${v}" "${i}" "${a[0]}" "${a[1]}" "${a[2]}" "${a[3]}" "${pos}"
