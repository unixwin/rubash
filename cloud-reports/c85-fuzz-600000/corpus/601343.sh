x=a
{
  for i in 1 2 3; do
    x+=a
    outer() {
      local x=$1
      inner() {
        local v=$x
        {
          case "$x$1" in
            [ab]*)
              printf '<%s>\n' "53:$?:$x"
              (exit 5)
            ;;&
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
        } 2>&1 >out
        echo "fd:$?"
        cat out
        return "$?"
      }
      ! inner b
      echo "fn:$?:$x"
    }
    outer bx
    if (( i == 2 )); then continue; fi
  done
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
