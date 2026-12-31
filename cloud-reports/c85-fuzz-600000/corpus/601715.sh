x=ab
v=$(
  i=0
  while (( i < 3 )); do
    (( ++i ))
    outer() {
      local x=$1
      inner() {
        local x=$1
        if [[ $x = a* ]]; then
          printf '%s\n' "20:$x:$1:$#"
          false
        else
          echo "no:$x"
        fi
        return 3
      }
      ! inner "$@"
      echo "fn:$?:$x"
    }
    outer a b
    if (( i > 1 )); then break; fi
    :
  done
)
echo "sub:$?:$v"
