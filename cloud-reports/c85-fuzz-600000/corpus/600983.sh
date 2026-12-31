x=ab
{
  read -r v
  case "$x" in
    a|b?)
      outer() {
        local x=$1
        inner() {
          local v=$x
          for ((i=1;i<=2;i++)); do
            for j in a b; do
              x+=z
              printf '<%s>\n' "58:$x:$1:$#" >&2
              false
              if (( i == 2 )); then continue 2; fi
              x+=a
            done
          done
        }
        ! inner b
        echo "fn:$?:$x"
      }
      outer bx
    ;;
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
} 3>&1 >out 2>&3 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
