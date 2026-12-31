k=2 task='k++, k*=3, --k'
v=$(( p=task, q=task, q-p ))
printf 'v=%s k=%s p=%s q=%s\n' "${v}" "${k}" "${p}" "${q}"
