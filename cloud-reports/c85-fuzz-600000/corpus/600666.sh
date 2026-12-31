x=b
(
  set -m
  (
    i=0
    until (( i >= 3 )); do
      (( ++i ))
      for j in a b; do
        if [[ $x = b* ]]; then continue 2; fi
        {
          outer() {
            local x=$1
            inner() {
              local -i n=$#
              printf '%s\n' "33:$x:$1:$#" >&2
              echo "err:$x" >&2
              return "$?"
            }
            ! inner b
            echo "fn:$?:$x"
          }
          outer bx
        } >>out 2>&1
        echo "fd:$?"
        cat out
        echo "iter:$?:$i"
      done
    done
    exit 0
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
