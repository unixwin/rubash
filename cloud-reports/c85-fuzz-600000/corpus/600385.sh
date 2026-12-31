x=ab
trap 'echo "EXIT:$?:$x"' EXIT
{
  (
    (
      outer() {
        local x=$1
        inner() {
          local v=$x
          {
            read -r v
            x+=z
            printf '<%s>\n' "73:$x:$i:$j"
            echo "err:$x" >&2
          } 3>&1 >out 2>&3 <<<"in-$x"
          echo "fd:$?"
          cat out
          return 3
        }
        inner a "$x" || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer bx
      exit 3
    ) &
    wait -n -p who
    echo "wait:$?:${who:+set}"
  )
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
