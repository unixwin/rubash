n=2 i=0 a=('n+=3' 'n*=4') fetch='a[i++]'
v=$(( left=fetch, right=fetch, right-left ))
printf 'v=%s i=%s n=%s left=%s right=%s\n' "${v}" "${i}" "${n}" "${left}" "${right}"
