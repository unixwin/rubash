i=2 a=0 b=9
if (( a=b=(i-=2) )); then
    branch=yes
else
    branch=no
fi
printf '%s a=%s b=%s i=%s\n' "$branch" "${a}" "${b}" "${i}"
