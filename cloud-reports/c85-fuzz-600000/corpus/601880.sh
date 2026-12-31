x=by
(
  set -m
  (
    case "$x$1" in
      a*)
        trap 'echo "EXIT:$?:$x" >&2' EXIT
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            [[ -n $x ]] && {
              v=$(
                x+=z
                printf '%s ' "74:$x:$v"
                :
              )
              echo "sub:$?:$v"
            } || echo "fallback:$?"
          }
          ! inner "$x" next
          echo "fn:$?:$x"
        }
        outer "$x" b
      ;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    exit "$?"
  ) &
  wait %1
  echo "wait:$?"
)
echo "end:$?:$x"
