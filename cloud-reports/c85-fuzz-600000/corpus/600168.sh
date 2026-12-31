x=by
{
  read -r v
  (
    (
      set -E
      trap 'echo "ERR:$?:$x"' ERR
      outer() {
        local x=$1
        inner() {
          local x=$1
          case "$x" in
            [ab]*)
              {
                x+=z
                printf '%s\n' "96:$x"
                [[ $x = a* ]]
              } | while IFS= read -r v; do echo "pipe:$v"; done
              echo "pipe:$?"
            ;;&
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
          return 3
        }
        inner a "$x" && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer bx
      trap - ERR
      exit 3
    ) &
    wait
    echo "wait:$?"
  )
} 2>&1 >out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
