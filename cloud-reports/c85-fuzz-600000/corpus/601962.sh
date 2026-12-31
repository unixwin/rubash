x=by
case "$x$1" in
  a|b?)
    (( $# == 0 )) && {
      outer() {
        local x=$1
        inner() {
          local v=$x
          set -o pipefail
          {
            printf '%s ' "39:$x:$1:$#"
            (( n % 2 ))
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
        }
        inner "$@" && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer "$x" b
    } || echo "fallback:$?"
  ;;
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
