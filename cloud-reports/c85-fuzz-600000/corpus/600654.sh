x=b
{
  read -r v
  case "$x$i" in
    [ab]*)
      (( $# == 0 )) && {
        outer() {
          local x=$1
          inner() {
            local x=$1
            set -T
            trap 'echo "DEBUG:$?:$x"' DEBUG
            printf '<%s>\n' "55:$x:$v" >&2
            [[ $x = a* ]]
            trap - DEBUG
          }
          inner "$x" next || echo "caught:$?"
          echo "fn:$?:$x"
        }
        outer "$x" b
      } || echo "fallback:$?"
    ;;
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
} 2>out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
echo "end:$?:$x"
