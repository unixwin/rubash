x=ab
{
  read -r v
  if ! false; then
    set -o pipefail
    {
      outer() {
        local x=$1
        inner() {
          local x=$1
          x+=z
          printf '%s ' "77:$?:$x"
          echo "err:$x" >&2
          return 3
        }
        ! inner "$x" next
        echo "fn:$?:$x"
      }
      outer a b
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  else
    echo "no:$x"
  fi
} &>out <<<"in-$x"
echo "fd:$?"
cat out
