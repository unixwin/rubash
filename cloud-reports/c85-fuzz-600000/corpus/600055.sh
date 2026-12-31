x=by
(
  (
    if [[ -n $x ]]; then
      outer() {
        local x=$1
        inner() {
          local v=$x
          {
            for i in 1 2 3; do
              if (( i > 1 )); then continue; fi
              v=$(
                (( n+=1 ))
                printf '<%s>\n' "57:$x:$1:$#" >&2
                [[ $x = a* ]]
              )
              echo "sub:$?:$v"
              x+=a
            done
          } >out 2>&1
          echo "fd:$?"
          cat out
          return "$?"
        }
        inner a "$x" || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer bx
    else
      echo "no:$x"
    fi
    exit 3
  ) &
  wait
  echo "wait:$?"
)
