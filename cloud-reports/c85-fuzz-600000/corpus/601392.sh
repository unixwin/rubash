x=b
(( $# == 0 )) && {
  (
    set -m
    (
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          {
            for ((i=1;i<=3;i++)); do
              echo "iter:$?:$i"
              (( n+=1 ))
              printf '<%s>\n' "72:$x:$i:$j"
              (exit 0)
              if (( i == 2 )); then break; fi
            done
          } >out 2>&1
          echo "fd:$?"
          cat out
          return "$?"
        }
        inner "$@"
        echo "fn:$?:$x"
      }
      outer a b
      exit "$?"
    ) &
    wait
    echo "wait:$?"
  )
} || echo "fallback:$?"
