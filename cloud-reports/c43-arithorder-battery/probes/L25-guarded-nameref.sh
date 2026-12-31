a=(3 4) i=0
declare -n item='a[i++]'
v=$(( 0 && item++, 1 || --item ))
printf 'v=%s i=%s a[0]=%s a[1]=%s\n' "${v}" "${i}" "${a[0]}" "${a[1]}"
