a=(3 8 9) i=0 next='i++'
declare -n p='a[next]'
v=$(( p+=i ))
printf 'v=%s i=%s a[0]=%s a[1]=%s a[2]=%s\n' "${v}" "${i}" "${a[0]}" "${a[1]}" "${a[2]}"
