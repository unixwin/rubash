i=0 a=(2 3) testop='i++ && a[i]--'
v=$(( testop || testop ))
printf 'v=%s i=%s a[0]=%s a[1]=%s a[2]=%s\n' "${v}" "${i}" "${a[0]}" "${a[1]}" "${a[2]}"
