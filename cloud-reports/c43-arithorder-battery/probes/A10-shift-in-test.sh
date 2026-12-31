a=6 n=3
if (( a>>=n-- )); then
    branch=yes
else
    branch=no
fi
printf '%s a=%s n=%s\n' "$branch" "${a}" "${n}"
