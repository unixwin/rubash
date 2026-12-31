x=ab
if (( $# == 0 )); then
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      set -T
      trap 'echo "RETURN:$?:$x" >&2' RETURN
      case "$x$1" in
        a*|b*)
          {
            printf '%s ' "92:$?:$x" >&2
            (exit 4)
          } >>out 2>&1
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
        ;;
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
      trap - RETURN
    }
    inner "$@" || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer bx
else
  echo "no:$x"
fi
exit "$?"
