x=b
case "$x" in
  a*)
    (
      set -m
      (
        i=0
        until (( i >= 2 )); do
          (( ++i ))
          for j in a b; do
            outer() {
              local x=$1
              inner() {
                local x=$1
                {
                  x+=z
                  printf '%s ' "55:$x:$v"
                  [[ $x = a* ]]
                } | while IFS= read -r v; do echo "pipe:$v"; done
                echo "pipe:$?"
                return "$?"
              }
              inner a "$x" || echo "caught:$?"
              echo "fn:$?:$x"
            }
            outer a b
            if (( i > 1 )); then break 2; fi
            x+=a
          done
        done
        exit 3
      ) &
      wait -f %+
      echo "wait:$?"
    )
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
exit "$?"
