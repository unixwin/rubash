k=7 m=2
if (( k%=++m )); then
    branch=yes
else
    branch=no
fi
printf '%s k=%s m=%s\n' "$branch" "${k}" "${m}"
