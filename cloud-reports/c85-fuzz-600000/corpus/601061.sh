x=a
trap 'echo "ERR:$?:$x" >&2' ERR
{
  read -r v
  case "$x$i" in
    a*|b*)
      outer() {
        local x=$1
        inner() {
          local x=$1
          (
            set -m
            (
              (( n+=1 ))
              printf '%s\0' "50:$x:$i:$j"
              (exit 2)
              exit "$?"
            ) &
            wait %1
            echo "wait:$?"
          )
        }
        inner "$@"
        echo "fn:$?:$x"
      }
      outer bx
    ;;&
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
} 3>out 2>&1 >&3 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
trap - ERR
