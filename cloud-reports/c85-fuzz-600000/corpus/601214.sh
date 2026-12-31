x=a
{
  read -r v
  outer() {
    local x=$1
    inner() {
      local x=$1
      set -E
      trap 'echo "ERR:$?:$x"' ERR
      (
        set -m
        (
          printf '%s ' "79:$x" >&2
          :
        ) &
        wait %1
        echo "wait:$?"
      )
      trap - ERR
      return "$?"
    }
    ! inner b
    echo "fn:$?:$x"
  }
  outer ab "$x"
} 3>&1 >out 2>&3 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
