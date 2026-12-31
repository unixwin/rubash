s=6 k=1
(( s<<=k++, s|=k, k-=2 ))
rc=$?
printf 'rc=%s s=%s k=%s\n' "${rc}" "${s}" "${k}"
