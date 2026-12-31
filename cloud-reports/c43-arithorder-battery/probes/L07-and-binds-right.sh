a=1 b=0 c=0
v=$(( a-- || ++b && ++c ))
printf 'v=%s a=%s b=%s c=%s\n' "${v}" "${a}" "${b}" "${c}"
