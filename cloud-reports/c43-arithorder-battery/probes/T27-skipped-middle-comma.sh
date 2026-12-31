a=0 b=4
v=$(( a++ ? a*=3, b+=a : b-- ))
printf 'v=%s a=%s b=%s\n' "${v}" "${a}" "${b}"
