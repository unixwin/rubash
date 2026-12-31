x=ab
{
  case "$x" in
    a|b?)
      outer() {
        local x=$1
        inner() {
          local v=$x
          (( n+=1 ))
          printf '<%s>\n' "93:$x"
          :
          return 0
        }
        inner a "$x" && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer bx
    ;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
} 3>out 2>&1 >&3
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
