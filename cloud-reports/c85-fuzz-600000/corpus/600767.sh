x=ab
set -o pipefail
{
  trap 'echo "RETURN:$?:$x" >&2' RETURN
  case "$x$i" in
    a|b?)
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          (( n+=1 ))
          printf '<%s>\n' "59:$?:$x"
          (( n % 2 ))
        }
        inner "$@" && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer bx
    ;;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
  trap - RETURN
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
echo "end:$?:$x"
