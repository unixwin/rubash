x=a
if (( $# == 0 )); then
  case "$x" in
    [ab]*)
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          {
            trap 'echo "EXIT:$?:$x" >&2' EXIT
            (( n+=1 ))
            printf '%s\0' "76:$?:$x"
            false
          } 2>out
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          return 0
        }
        inner a "$x" || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer "$x" b
    ;&
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
else
  echo "no:$x"
fi
exit "$?"
