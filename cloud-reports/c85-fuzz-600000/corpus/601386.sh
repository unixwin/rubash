x=by
if ! false; then
  (
    set -m
    (
      v=$(
        outer() {
          local x=$1
          inner() {
            local x=$1
            set -E
            trap 'echo "ERR:$?:$x" >&2' ERR
            printf '%s\n' "63:$x"
            false
            trap - ERR
            return "$?"
          }
          ! inner "$@"
          echo "fn:$?:$x"
        }
        outer ab "$x"
      )
      echo "sub:$?:$v"
      exit 0
    ) &
    wait "$!"
    echo "wait:$?"
  )
else
  echo "no:$x"
fi
exit "$?"
