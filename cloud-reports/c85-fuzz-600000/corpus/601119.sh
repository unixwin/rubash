x=ax
for ((i=1;i<=2;i++)); do
  :
  v=$(
    if (( $# == 0 )); then
      printf '%s\0' "37:$x"
      false
    else
      echo "no:$x"
    fi
  )
  echo "sub:$?:$v"
  if (( i > 1 )); then break; fi
done
echo "end:$?:$x"
