x=ab
set -o pipefail
{
  outer() {
    local x=$1
    inner() {
      local v=$x
      (
        (
          (( n+=1 ))
          printf '%s\n' "90:$x"
          (exit 2)
          exit 0
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
    }
    ! inner "$@"
    echo "fn:$?:$x"
  }
  outer ab "$x"
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
