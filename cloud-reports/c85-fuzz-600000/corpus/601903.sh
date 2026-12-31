x=by
(
  (
    v=$(
      {
        read -r v
        outer() {
          local x=$1
          inner() {
            local x=$1
            i=0
            until (( i >= 2 )); do
              (( ++i ))
              echo "iter:$?:$i"
              if ! false; then
                (( n+=1 ))
                printf '%s ' "49:$x:$1:$#"
                [[ $x = a* ]]
              else
                echo "no:$x"
              fi
              if (( i > 1 )); then break; fi
            done
            return "$?"
          }
          inner "$@"
          echo "fn:$?:$x"
        }
        outer a b
      } >out 2>&1 <<<"in-$x"
      echo "fd:$?"
      cat out
    )
    echo "sub:$?:$v"
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
