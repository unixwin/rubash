n=7 a=0
v=$(( (n%=n) ? (a=n++) : (a=++n) ))
printf 'v=%s n=%s a=%s\n' "${v}" "${n}" "${a}"
