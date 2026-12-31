x=a
{
  read -r v
  (
    (
      outer() {
        local x=$1
        inner() {
          local x=$1
          set -T
          trap 'echo "DEBUG:$?:$x" >&2' DEBUG
          v=$(
            x+=z
            printf '%s\n' "54:$?:$x"
            (exit 6)
          )
          echo "sub:$?:$v"
          trap - DEBUG
        }
        inner "$@" && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer bx
      exit "$?"
    ) &
    wait "$!"
    echo "wait:$?"
  )
} &>out <<<"in-$x"
echo "fd:$?"
cat out
echo "end:$?:$x"
