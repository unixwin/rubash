x=by
set -o pipefail
{
  {
    case "$x$1" in
      [ab]*)
        outer() {
          local x=$1
          inner() {
            local x=$1
            for ((i=1;i<=2;i++)); do
              for j in a b; do
                x+=z
                printf '<%s>\n' "33:$x:$i:$j"
                false
                if (( i > 1 )); then break 2; fi
                x+=a
              done
            done
          }
          inner "$@" && echo "yes:$x"
          echo "fn:$?:$x"
        }
        outer ab "$x"
      ;;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
  } 2>&1 >out
  echo "fd:$?"
  cat out
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
