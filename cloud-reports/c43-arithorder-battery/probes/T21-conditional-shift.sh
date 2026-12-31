s=0 m=5
v=$(( m <<= (s++ ? ++s : s++) ))
printf 'v=%s s=%s m=%s\n' "${v}" "${s}" "${m}"
