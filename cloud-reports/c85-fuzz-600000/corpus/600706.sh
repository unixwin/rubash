x=a
{
  {
    set -E
    trap 'echo "ERR:$?:$x" >&2' ERR
    outer() {
      local x=$1
      inner() {
        local x=$1
        printf '%s\0' "96:$x:$1:$#" >&2
        echo "err:$x" >&2
      }
      ! inner a "$x"
      echo "fn:$?:$x"
    }
    outer ab "$x"
    trap - ERR
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} 3>out 2>&1 >&3
echo "fd:$?"
cat out
