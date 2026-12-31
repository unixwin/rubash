k=2 a=(0 7 9)
if (( r=a[i=--k] )); then
    branch=yes
else
    branch=no
fi
printf '%s i=%s k=%s r=%s\n' "$branch" "${i}" "${k}" "${r}"
