p=0 a=(4 5)
if (( a[p++]=p-1 )); then
    branch=yes
else
    branch=no
fi
printf '%s a[0]=%s a[1]=%s p=%s\n' "$branch" "${a[0]}" "${a[1]}" "${p}"
