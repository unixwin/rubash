x=by
trap 'echo "EXIT:$?:$x"' EXIT
v=$(
  i=0
  until (( i >= 2 )); do
    (( ++i ))
    x+=z
    printf '%s\0' "52:$?:$x"
    (( n % 2 ))
    if [[ $x = b* ]]; then break; fi
    echo "iter:$?:$i"
  done
)
echo "sub:$?:$v"
echo "end:$?:$x"
