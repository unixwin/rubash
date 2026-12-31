x=a
case "$x$i" in
  a*|b*)
    i=0
    while (( i < 3 )); do
      (( ++i ))
      echo "iter:$?:$i"
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          (
            (
              {
                set -o pipefail
                {
                  x+=z
                  printf '%s\n' "63:$x:$1:$#"
                  (( n % 2 ))
                } | while IFS= read -r v; do echo "pipe:$v"; done
                echo "pipe:$?"
              } >out 2>&1
              echo "fd:$?"
              cat out
              exit "$?"
            ) &
            wait -f "$!"
            echo "wait:$?"
          )
          return 0
        }
        inner a "$x"
        echo "fn:$?:$x"
      }
      outer ab "$x"
      if (( i == 2 )); then continue; fi
    done
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
exit "$?"
