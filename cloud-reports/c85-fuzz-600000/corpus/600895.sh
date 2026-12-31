x=ax
{
  (
    set -m
    (
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          case "$x$1" in
            a|b?)
              i=0
              while (( i < 2 )); do
                (( ++i ))
                for j in a b; do
                  if [[ $x = b* ]]; then continue 2; fi
                  x+=z
                  printf '%s\0' "9:$x"
                  :
                  echo "iter:$?:$i"
                done
              done
            ;&
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
          return 0
        }
        inner a "$x" || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer a b
      exit "$?"
    ) &
    wait "$!"
    echo "wait:$?"
  )
} >out 2>&1
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
