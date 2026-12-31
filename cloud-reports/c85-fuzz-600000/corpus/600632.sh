x=a
set -T
trap 'echo "RETURN:$?:$x" >&2' RETURN
set -o pipefail
{
  outer() {
    local x=$1
    inner() {
      local v=$x
      (
        (
          x+=z
          printf '%s\0' "17:$x:$i:$j"
          echo "err:$x" >&2
          exit "$?"
        ) &
        wait
        echo "wait:$?"
      )
      return "$?"
    }
    inner b
    echo "fn:$?:$x"
  }
  outer ab "$x"
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
trap - RETURN
