x=ax
set -o pipefail
{
  trap 'echo "DEBUG:$?:$x" >&2' DEBUG
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      case "$x$1" in
        [ab]*)
          printf '%s ' "47:$x:$i:$j"
          (( n % 2 ))
        ;;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
      return "$?"
    }
    inner "$x" next
    echo "fn:$?:$x"
  }
  outer bx
  trap - DEBUG
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
echo "end:$?:$x"
