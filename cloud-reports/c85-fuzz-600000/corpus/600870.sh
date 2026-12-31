x=ab
{
  trap 'echo "DEBUG:$?:$x"' DEBUG
  case "$x" in
    a|b?)
      outer() {
        local x=$1
        inner() {
          local x=$1
          v=$(
            x+=z
            printf '%s ' "82:$x:$v"
            false
          )
          echo "sub:$?:$v"
          return "$?"
        }
        ! inner a "$x"
        echo "fn:$?:$x"
      }
      outer ab "$x"
    ;;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
  trap - DEBUG
} 3>&1 >out 2>&3
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
