a=1 b=7 c=4
v=$(( t=a, a=b++, b=c--, c=t+b ))
printf 'v=%s a=%s b=%s c=%s t=%s\n' "${v}" "${a}" "${b}" "${c}" "${t}"
