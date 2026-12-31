x=a
v=$(
  {
    read -r v
    set -E
    trap 'echo "ERR:$?:$x" >&2' ERR
    case "$x" in
      a|b?)
        outer() {
          local x=$1
          inner() {
            local x=$1
            x+=z
            printf '%s\n' "54:$x:$i:$j"
            echo "err:$x" >&2
            return 0
          }
          inner "$@" && echo "yes:$x"
          echo "fn:$?:$x"
        }
        outer bx
      ;;
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    trap - ERR
  } 2>&1 >out <<<"in-$x"
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
)
echo "sub:$?:$v"
echo "end:$?:$x"
