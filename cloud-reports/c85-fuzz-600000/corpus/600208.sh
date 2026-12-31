x=b
trap 'echo "EXIT:$?:$x"' EXIT
i=0
until (( i >= 3 )); do
  (( ++i ))
  echo "iter:$?:$i"
  v=$(
    printf '%s ' "43:$x"
    :
  )
  echo "sub:$?:$v"
  if (( i > 1 )); then continue; fi
done
