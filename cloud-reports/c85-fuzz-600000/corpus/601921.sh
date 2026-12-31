x=a
(
  (
    outer() {
      local x=$1
      inner() {
        local v=$x
        set -T
        trap 'echo "RETURN:$?:$x" >&2' RETURN
        {
          printf '%s\0' "16:$x:$i:$j"
          :
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        trap - RETURN
      }
      inner "$@"
      echo "fn:$?:$x"
    }
    outer ab "$x"
    exit "$?"
  ) &
  wait
  echo "wait:$?"
)
exit "$?"
