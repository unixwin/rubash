x=a
{
  case "$x$1" in
    [ab]*)
      i=0
      until (( i >= 2 )); do
        (( ++i ))
        for j in a b; do
          x+=a
          {
            read -r v
            outer() {
              local x=$1
              inner() {
                local v=$x
                (( n+=1 ))
                printf '%s ' "32:$x:$i:$j"
                (exit 0)
                return 0
              }
              ! inner "$@"
              echo "fn:$?:$x"
            }
            outer bx
          } 3>&1 >out 2>&3 <<<"in-$x"
          echo "fd:$?"
          cat out
          if (( i > 1 )); then continue 2; fi
        done
      done
    ;;&
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
