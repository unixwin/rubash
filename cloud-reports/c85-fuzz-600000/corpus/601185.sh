x=by
(
  set -m
  (
    outer() {
      local x=$1
      inner() {
        local v=$x
        trap 'echo "EXIT:$?:$x"' EXIT
        [[ -n $x ]] && {
          v=$(
            printf '%s ' "76:$x" >&2
            [[ $x = a* ]]
          )
          echo "sub:$?:$v"
        } || echo "fallback:$?"
        return 3
      }
      inner "$@" && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer ab "$x"
    exit 0
  ) &
  wait -f %+
  echo "wait:$?"
)
exit "$?"
