x=a
trap 'echo "EXIT:$?:$x" >&2' EXIT
(( $# == 0 )) && {
  i=0
  while (( i < 3 )); do
    (( ++i ))
    {
      (
        set -m
        (
          outer() {
            local x=$1
            inner() {
              local -i n=$#
              (( n+=1 ))
              printf '%s\0' "26:$x" >&2
              echo "err:$x" >&2
              return "$?"
            }
            inner b && echo "yes:$x"
            echo "fn:$?:$x"
          }
          outer bx
          exit 0
        ) &
        wait
        echo "wait:$?"
      )
    } 2>&1 >out
    echo "fd:$?"
    cat out
    if [[ $x = b* ]]; then break; fi
    x+=a
  done
} || echo "fallback:$?"
