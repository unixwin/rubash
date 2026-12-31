x=a
trap 'echo "ERR:$?:$x" >&2' ERR
{
  case "$x$1" in
    [ab]*)
      outer() {
        local x=$1
        inner() {
          local v=$x
          v=$(
            printf '%s ' "12:$x:$i:$j" >&2
            false
          )
          echo "sub:$?:$v"
          return 3
        }
        inner a "$x" && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer ab "$x"
    ;;
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
} 3>&1 >out 2>&3
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
trap - ERR
