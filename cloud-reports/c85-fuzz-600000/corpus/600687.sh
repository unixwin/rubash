x=a
set -o pipefail
{
  (
    set -m
    (
      outer() {
        local x=$1
        inner() {
          local x=$1
          {
            read -r v
            printf '<%s>\n' "81:$x:$v"
            [[ $x = a* ]]
          } 3>&1 >out 2>&3 <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          return 0
        }
        ! inner "$x" next
        echo "fn:$?:$x"
      }
      outer ab "$x"
      exit 3
    ) &
    wait %1
    echo "wait:$?"
  )
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
