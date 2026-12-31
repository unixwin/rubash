a=2 b=6
v=$(( (a+=b, b--) - (b+=a, a++) ))
printf 'v=%s a=%s b=%s\n' "${v}" "${a}" "${b}"
