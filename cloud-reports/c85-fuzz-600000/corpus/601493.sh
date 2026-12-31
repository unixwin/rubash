x=by
(
  set -m
  (
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        if (( $# == 0 )); then
          case "$x$1" in
            a|b?)
              v=$(
                printf '<%s>\n' "13:$?:$x"
                echo "err:$x" >&2
              )
              echo "sub:$?:$v"
            ;&
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
        else
          echo "no:$x"
        fi
      }
      inner "$@"
      echo "fn:$?:$x"
    }
    outer a b
    exit "$?"
  ) &
  wait "$!"
  echo "wait:$?"
)
