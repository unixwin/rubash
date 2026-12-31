x=ab
{
  (
    set -m
    (
      outer() {
        local x=$1
        inner() {
          local x=$1
          case "$x" in
            a*|b*)
              [[ $x = a* ]] && {
                {
                  x+=z
                  printf '%s\n' "51:$x:$i:$j"
                  (exit 3)
                } | while IFS= read -r v; do echo "pipe:$v"; done
                echo "pipe:$?"
              } || echo "fallback:$?"
            ;;&
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
          return 0
        }
        inner b && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer ab "$x"
      exit 0
    ) &
    wait %1
    echo "wait:$?"
  )
} 3>&1 >out 2>&3
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
