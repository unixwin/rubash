x=b
{
  read -r v
  case "$x" in
    [ab]*)
      if (( $# == 0 )); then
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            set -o pipefail
            {
              printf '%s ' "86:$x" >&2
              [[ $x = a* ]]
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
            return "$?"
          }
          inner b || echo "caught:$?"
          echo "fn:$?:$x"
        }
        outer ab "$x"
      else
        echo "no:$x"
      fi
    ;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
} >out 2>&1 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
