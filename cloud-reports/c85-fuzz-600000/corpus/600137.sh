x=b
{
  read -r v
  (
    (
      outer() {
        local x=$1
        inner() {
          local x=$1
          [[ $x = a* ]] && {
            v=$(
              x+=z
              printf '<%s>\n' "80:$?:$x"
              false
            )
            echo "sub:$?:$v"
          } || echo "fallback:$?"
          return 0
        }
        ! inner a "$x"
        echo "fn:$?:$x"
      }
      outer a b
      exit 3
    ) &
    wait -n -p who
    echo "wait:$?:${who:+set}"
  )
} 3>&1 >out 2>&3 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
