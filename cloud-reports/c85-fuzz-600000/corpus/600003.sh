x=by
case "$x" in
  [ab]*)
    trap 'echo "EXIT:$?:$x"' EXIT
    (
      (
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            if [[ -n $x ]]; then
              v=$(
                printf '%s\0' "17:$x"
                echo "err:$x" >&2
              )
              echo "sub:$?:$v"
            else
              echo "no:$x"
            fi
            return 3
          }
          ! inner b
          echo "fn:$?:$x"
        }
        outer ab "$x"
        exit 0
      ) &
      wait
      echo "wait:$?"
    )
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
exit "$?"
