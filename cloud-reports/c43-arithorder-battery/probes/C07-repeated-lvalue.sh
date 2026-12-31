n=2
v=$(( n+=n++, n*=++n, n-=n-- ))
printf 'v=%s n=%s\n' "${v}" "${n}"
