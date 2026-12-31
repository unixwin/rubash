x=b
outer() {
  local x=$1
  inner() {
    local x=$1
    v=$(
      i=0
      while (( i < 3 )); do
        (( ++i ))
        for j in a b; do
          x+=a
          printf '%s\n' "34:$x:$v"
          :
          if [[ $x = b* ]]; then continue 2; fi
        done
      done
    )
    echo "sub:$?:$v"
    return 3
  }
  ! inner "$x" next
  echo "fn:$?:$x"
}
outer a b
echo "end:$?:$x"
