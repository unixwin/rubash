x=b
v=$(
  (
    set -m
    (
      {
        if (( $# == 0 )); then
          printf '%s\n' "5:$x:$v"
          (( n % 2 ))
        else
          echo "no:$x"
        fi
      } >out 2>&1
      echo "fd:$?"
      cat out
      exit "$?"
    ) &
    wait
    echo "wait:$?"
  )
)
echo "sub:$?:$v"
