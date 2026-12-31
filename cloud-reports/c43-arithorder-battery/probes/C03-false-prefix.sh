n=1 m=4
(( n-=1, m*=3, n+=m ))
rc=$?
printf 'rc=%s n=%s m=%s\n' "${rc}" "${n}" "${m}"
