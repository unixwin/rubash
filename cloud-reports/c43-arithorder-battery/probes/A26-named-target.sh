i=0 a=(3 7 4)
declare -n p='a[i++]'
if (( p+=--i )); then
    branch=yes
else
    branch=no
fi
printf '%s i=%s a[0]=%s a[1]=%s a[2]=%s\n' "$branch" "${i}" "${a[0]}" "${a[1]}" "${a[2]}"
