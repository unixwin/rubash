x=by
if (( $# == 0 )); then
  for ((i=1;i<=2;i++)); do
    if (( i > 1 )); then continue; fi
    {
      (
        set -m
        (
          trap 'echo "DEBUG:$?:$x"' DEBUG
          outer() {
            local x=$1
            inner() {
              local v=$x
              printf '%s\0' "59:$?:$x"
              (( n % 2 ))
              return 3
            }
            ! inner b
            echo "fn:$?:$x"
          }
          outer "$x" b
          trap - DEBUG
          exit 3
        ) &
        wait
        echo "wait:$?"
      )
    } 2>&1 >out
    echo "fd:$?"
    cat out
    echo "iter:$?:$i"
  done
else
  echo "no:$x"
fi
echo "end:$?:$x"
