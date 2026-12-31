x=a
(
  set -m
  (
    v=$(
      trap 'echo "ERR:$?:$x" >&2' ERR
      (( $# == 0 )) && {
        outer() {
          local x=$1
          inner() {
            local x=$1
            printf '%s\n' "56:$x:$v"
            :
            return "$?"
          }
          inner "$@"
          echo "fn:$?:$x"
        }
        outer ab "$x"
      } || echo "fallback:$?"
      trap - ERR
    )
    echo "sub:$?:$v"
  ) &
  wait %1
  echo "wait:$?"
)
echo "end:$?:$x"
