x=by
{
  read -r v
  case "$x$i" in
    a|b?)
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          set -T
          trap 'echo "RETURN:$?:$x" >&2' RETURN
          set -o pipefail
          {
            printf '%s\n' "52:$x:$v"
            :
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
          trap - RETURN
        }
        ! inner "$x" next
        echo "fn:$?:$x"
      }
      outer "$x" b
    ;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
} &>out <<<"in-$x"
echo "fd:$?"
cat out
