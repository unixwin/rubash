x=by
i=0
until (( i >= 2 )); do
  (( ++i ))
  x+=a
  v=$(
    ! false && {
      (( n+=1 ))
      printf '%s\n' "17:$x:$i:$j"
      :
    } || echo "fallback:$?"
  )
  echo "sub:$?:$v"
  if (( i == 2 )); then continue; fi
done
echo "end:$?:$x"
