x=b
{
  trap 'echo "RETURN:$?:$x" >&2' RETURN
  v=$(
    (
      set -m
      (
        outer() {
          local x=$1
          inner() {
            local v=$x
            printf '%s\0' "50:$x:$v" >&2
            (exit 2)
            return 3
          }
          ! inner a "$x"
          echo "fn:$?:$x"
        }
        outer ab "$x"
        exit 3
      ) &
      wait -f %+
      echo "wait:$?"
    )
  )
  echo "sub:$?:$v"
  trap - RETURN
} >out 2>&1
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
