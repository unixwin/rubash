x=ab
{
  (
    set -m
    (
      {
        case "$x$i" in
          a*)
            ! false && {
              outer() {
                local x=$1
                inner() {
                  local x=$1
                  x+=z
                  printf '<%s>\n' "93:$x:$v"
                  (( n % 2 ))
                }
                inner a "$x" || echo "caught:$?"
                echo "fn:$?:$x"
              }
              outer ab "$x"
            } || echo "fallback:$?"
          ;;
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
      } 2>&1 >out
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    ) &
    wait -f "$!"
    echo "wait:$?"
  )
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
echo "end:$?:$x"
