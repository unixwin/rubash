x=by
if ! false; then
  i=0
  while (( i < 2 )); do
    (( ++i ))
    for j in a b; do
      :
      outer() {
        local x=$1
        inner() {
          local x=$1
          v=$(
            trap 'echo "EXIT:$?:$x"' EXIT
            printf '%s\0' "99:$x:$v"
            (( n % 2 ))
          )
          echo "sub:$?:$v"
          return 0
        }
        inner b && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer a b
      if (( i > 1 )); then continue 2; fi
    done
  done
else
  echo "no:$x"
fi
