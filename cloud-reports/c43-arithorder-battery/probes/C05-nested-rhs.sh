n=4 j=2
v=$(( n=(j++, j*=n, --j), j+=n ))
printf 'v=%s n=%s j=%s\n' "${v}" "${n}" "${j}"
