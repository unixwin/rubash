x=by
case "$x$i" in
  [ab]*)
    i=0
    while (( i < 2 )); do
      (( ++i ))
      (
        (
          {
            read -r v
            outer() {
              local x=$1
              inner() {
                local -i n=$#
                printf '%s ' "75:$x:$v"
                false
                return 3
              }
              inner b || echo "caught:$?"
              echo "fn:$?:$x"
            }
            outer a b
          } 3>out 2>&1 >&3 <<<"in-$x"
          echo "fd:$?"
          cat out
        ) &
        wait "$!"
        echo "wait:$?"
      )
      if [[ $x = b* ]]; then break; fi
      x+=a
    done
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
