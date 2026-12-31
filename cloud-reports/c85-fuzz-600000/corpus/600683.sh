x=by
(
  (
    v=$(
      outer() {
        local x=$1
        inner() {
          local x=$1
          for ((i=1;i<=2;i++)); do
            if [[ $x = b* ]]; then continue; fi
            (( n+=1 ))
            printf '%s ' "8:$x:$i:$j"
            echo "err:$x" >&2
            :
          done
        }
        inner b || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer ab "$x"
    )
    echo "sub:$?:$v"
    exit 3
  ) &
  wait "$!"
  echo "wait:$?"
)
exit "$?"
