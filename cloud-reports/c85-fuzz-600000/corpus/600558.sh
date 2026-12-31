x=by
i=0
while (( i < 2 )); do
  (( ++i ))
  echo "iter:$?:$i"
  {
    ! false && {
      case "$x" in
        [ab]*)
          outer() {
            local x=$1
            inner() {
              local x=$1
              printf '%s\n' "41:$?:$x"
              false
              return 3
            }
            inner "$x" next && echo "yes:$x"
            echo "fn:$?:$x"
          }
          outer ab "$x"
        ;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
    } || echo "fallback:$?"
  } 3>&1 >out 2>&3
  echo "fd:$?"
  cat out
  if (( i == 2 )); then break; fi
done
