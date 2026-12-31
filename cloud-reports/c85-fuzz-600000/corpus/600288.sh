x=b
case "$x" in
  [ab]*)
    if (( $# == 0 )); then
      trap 'echo "RETURN:$?:$x" >&2' RETURN
      v=$(
        outer() {
          local x=$1
          inner() {
            local x=$1
            (
              set -m
              (
                x+=z
                printf '%s\0' "40:$x" >&2
                (( n % 2 ))
                exit 3
              ) &
              wait "$!"
              echo "wait:$?"
            )
            return "$?"
          }
          ! inner b
          echo "fn:$?:$x"
        }
        outer "$x" b
      )
      echo "sub:$?:$v"
      trap - RETURN
    else
      echo "no:$x"
    fi
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
