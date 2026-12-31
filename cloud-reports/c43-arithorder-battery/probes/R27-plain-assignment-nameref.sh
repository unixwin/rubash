a=(2 5 7) i=0
declare -n p='a[i++]'
v=$(( p=++i ))
printf 'v=%s i=%s a[0]=%s a[1]=%s a[2]=%s\n' "${v}" "${i}" "${a[0]}" "${a[1]}" "${a[2]}"
