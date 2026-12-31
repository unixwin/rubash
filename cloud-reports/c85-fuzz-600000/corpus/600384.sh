x=a
(
  set -m
  (
    i=0
    while (( i < 3 )); do
      (( ++i ))
      :
      {
        set -T
        trap 'echo "DEBUG:$?:$x"' DEBUG
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            printf '%s\n' "28:$x:$1:$#"
            :
            return 3
          }
          inner "$x" next || echo "caught:$?"
          echo "fn:$?:$x"
        }
        outer bx
        trap - DEBUG
      } 3>out 2>&1 >&3
      echo "fd:$?"
      cat out
      if [[ $x = b* ]]; then break; fi
    done
    exit 3
  ) &
  wait %1
  echo "wait:$?"
)
