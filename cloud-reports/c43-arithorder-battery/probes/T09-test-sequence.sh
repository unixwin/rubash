g=3 n=2
v=$(( (n+=g, g-=n) ? n*g++ : ++n ))
printf 'v=%s g=%s n=%s\n' "${v}" "${g}" "${n}"
