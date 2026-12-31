i=0 flag=0
if (( flag=--i )); then
    branch=yes
else
    branch=no
fi
printf '%s i=%s flag=%s\n' "$branch" "${i}" "${flag}"
