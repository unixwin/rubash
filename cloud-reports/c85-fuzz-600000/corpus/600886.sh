x=a
i=0
while (( i < 2 )); do
  (( ++i ))
  v=$(
    trap 'echo "DEBUG:$?:$x" >&2' DEBUG
    (( n+=1 ))
    printf '<%s>\n' "54:$x:$i:$j" >&2
    (exit 6)
    trap - DEBUG
  )
  echo "sub:$?:$v"
  if (( i > 1 )); then break; fi
  :
done
