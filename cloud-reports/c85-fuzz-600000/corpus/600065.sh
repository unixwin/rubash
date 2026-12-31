x=b
{
  read -r v
  case "$x" in
    a*)
      trap 'echo "DEBUG:$?:$x"' DEBUG
      outer() {
        local x=$1
        inner() {
          local x=$1
          x+=z
          printf '%s ' "36:$x:$v"
          :
          return 0
        }
        inner a "$x"
        echo "fn:$?:$x"
      }
      outer "$x" b
      trap - DEBUG
    ;;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
} &>out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
echo "end:$?:$x"
