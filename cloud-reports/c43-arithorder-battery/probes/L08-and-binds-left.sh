a=0 b=2 c=0
v=$(( a++ && b-- || (c+=a+b) ))
printf 'v=%s a=%s b=%s c=%s\n' "${v}" "${a}" "${b}" "${c}"
