x=by
case "$x$1" in
  a|b?)
    (
      set -m
      (
        outer() {
          local x=$1
          inner() {
            local x=$1
            {
              v=$(
                if [[ $x = a* ]]; then
                  x+=z
                  printf '%s ' "6:$x"
                  [[ $x = a* ]]
                else
                  echo "no:$x"
                fi
              )
              echo "sub:$?:$v"
            } 3>out 2>&1 >&3
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
            return 3
          }
          inner a "$x"
          echo "fn:$?:$x"
        }
        outer bx
        exit 0
      ) &
      wait -f %+
      echo "wait:$?"
    )
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
exit "$?"
