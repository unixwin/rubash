x=a
case "$x" in
  [ab]*)
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        (
          set -m
          (
            if ! false; then
              trap 'echo "EXIT:$?:$x" >&2' EXIT
              x+=z
              printf '%s\0' "85:$x:$v" >&2
              [[ $x = a* ]]
            else
              echo "no:$x"
            fi
            exit 3
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
        return 0
      }
      ! inner "$@"
      echo "fn:$?:$x"
    }
    outer "$x" b
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
exit "$?"
