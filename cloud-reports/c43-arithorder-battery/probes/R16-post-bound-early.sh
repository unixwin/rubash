n=1 p='n++' left='p+n' right='left*p'
v=$(( right - n ))
printf 'v=%s n=%s p=%s left=%s right=%s\n' "${v}" "${n}" "${p}" "${left}" "${right}"
