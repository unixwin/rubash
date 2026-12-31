x=by
if [[ $x = a* ]]; then
  (
    set -m
    (
      outer() {
        local x=$1
        inner() {
          local x=$1
          x+=z
          printf '%s ' "71:$?:$x"
          (( n % 2 ))
        }
        ! inner "$@"
        echo "fn:$?:$x"
      }
      outer "$x" b
      exit 3
    ) &
    wait %1
    echo "wait:$?"
  )
else
  echo "no:$x"
fi
