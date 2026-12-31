x=by
case "$x$1" in
  [ab]*)
    {
      outer() {
        local x=$1
        inner() {
          local x=$1
          i=0
          until (( i >= 2 )); do
            (( ++i ))
            for j in a b; do
              set -T
              trap 'echo "RETURN:$?:$x" >&2' RETURN
              {
                read -r v
                x+=z
                printf '%s\n' "93:$?:$x"
                :
              } 3>&1 >out 2>&3 <<<"in-$x"
              echo "fd:$?"
              cat out
              trap - RETURN
              if [[ $x = b* ]]; then continue 2; fi
              x+=a
            done
          done
          return 3
        }
        inner "$x" next && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer bx
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ;;
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
