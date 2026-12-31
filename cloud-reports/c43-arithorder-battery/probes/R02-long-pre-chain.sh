n=7 d='--n' c=d b=c a=b
v=$(( a+n ))
printf 'v=%s a=%s b=%s c=%s d=%s n=%s\n' "${v}" "${a}" "${b}" "${c}" "${d}" "${n}"
