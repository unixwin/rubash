x=b
set -o pipefail
{
  case "$x$1" in
    [ab]*)
      outer() {
        local x=$1
        inner() {
          local x=$1
          trap 'echo "DEBUG:$?:$x" >&2' DEBUG
          (
            set -m
            (
              x+=z
              printf '<%s>\n' "47:$x" >&2
              [[ $x = a* ]]
              exit "$?"
            ) &
            wait -f "$!"
            echo "wait:$?"
          )
          trap - DEBUG
          return 3
        }
        inner a "$x" && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer ab "$x"
    ;;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
