n=1 bad='1/0' a='n-- || bad' b=a
(( b ))
rc=$?
printf 'rc=%s n=%s a=%s b=%s\n' "${rc}" "${n}" "${a}" "${b}"
