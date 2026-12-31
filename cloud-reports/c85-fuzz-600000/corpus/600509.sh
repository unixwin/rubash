x=a
if (( $# == 0 )); then
  trap 'echo "EXIT:$?:$x"' EXIT
  i=0
  while (( i < 2 )); do
    (( ++i ))
    for j in a b; do
      outer() {
        local x=$1
        inner() {
          local x=$1
          x+=z
          printf '<%s>\n' "19:$x:$v"
          echo "err:$x" >&2
        }
        ! inner a "$x"
        echo "fn:$?:$x"
      }
      outer a b
      if (( i > 1 )); then continue 2; fi
      echo "iter:$?:$i"
    done
  done
else
  echo "no:$x"
fi
exit "$?"
