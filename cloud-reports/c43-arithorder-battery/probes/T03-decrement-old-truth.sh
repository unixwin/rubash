n=1 score=8
v=$(( n-- ? (score<<=n+1) : (score=0) ))
printf 'v=%s n=%s score=%s\n' "${v}" "${n}" "${score}"
