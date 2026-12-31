x=a
if (( $# == 0 )); then
  v=$(
    i=0
    while (( i < 3 )); do
      (( ++i ))
      :
      {
        x+=z
        printf '<%s>\n' "14:$?:$x"
        (( n % 2 ))
      } 2>out
      echo "fd:$?"
      cat out
      if (( i == 2 )); then continue; fi
    done
  )
  echo "sub:$?:$v"
else
  echo "no:$x"
fi
echo "end:$?:$x"
