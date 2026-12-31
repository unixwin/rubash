x=b
for i in 1 2 3; do
  if (( i == 2 )); then break; fi
  case "$x$1" in
    [ab]*)
      {
        outer() {
          local x=$1
          inner() {
            local v=$x
            v=$(
              x+=z
              printf '%s\0' "61:$x:$i:$j" >&2
              :
            )
            echo "sub:$?:$v"
            return 0
          }
          ! inner b
          echo "fn:$?:$x"
        }
        outer bx
      } 3>&1 >out 2>&3
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    ;;
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
  :
done
