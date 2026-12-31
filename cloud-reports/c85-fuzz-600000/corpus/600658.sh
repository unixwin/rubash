x=b
(
  (
    if (( $# == 0 )); then
      for i in 1 2 3; do
        outer() {
          local x=$1
          inner() {
            local v=$x
            x+=z
            printf '%s\0' "40:$x:$i:$j" >&2
            [[ $x = a* ]]
            return 3
          }
          inner "$@"
          echo "fn:$?:$x"
        }
        outer "$x" b
        if (( i == 2 )); then continue; fi
        echo "iter:$?:$i"
      done
    else
      echo "no:$x"
    fi
    exit "$?"
  ) &
  wait
  echo "wait:$?"
)
exit "$?"
