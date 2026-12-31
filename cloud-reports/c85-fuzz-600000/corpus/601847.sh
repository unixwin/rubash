x=by
set -o pipefail
{
  (( $# == 0 )) && {
    {
      read -r v
      outer() {
        local x=$1
        inner() {
          local x=$1
          x+=z
          printf '%s ' "66:$x:$i:$j" >&2
          [[ $x = a* ]]
          return 0
        }
        inner a "$x" && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer "$x" b
    } 2>&1 >out <<<"in-$x"
    echo "fd:$?"
    cat out
  } || echo "fallback:$?"
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
