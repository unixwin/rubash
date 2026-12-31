x=by
if [[ $x = a* ]]; then
  (
    (
      {
        outer() {
          local x=$1
          inner() {
            local x=$1
            i=0
            until (( i >= 3 )); do
              (( ++i ))
              if (( i > 1 )); then break; fi
              x+=z
              printf '%s\n' "86:$x:$1:$#"
              [[ $x = a* ]]
              echo "iter:$?:$i"
            done
          }
          inner "$x" next && echo "yes:$x"
          echo "fn:$?:$x"
        }
        outer bx
      } >out 2>&1
      echo "fd:$?"
      cat out
      exit 0
    ) &
    wait "$!"
    echo "wait:$?"
  )
else
  echo "no:$x"
fi
