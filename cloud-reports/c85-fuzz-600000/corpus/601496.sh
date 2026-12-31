x=ab
case "$x" in
  [ab]*)
    (
      set -m
      (
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            set -o pipefail
            {
              for i in 1 2 3; do
                if (( i > 1 )); then continue; fi
                {
                  printf '%s\0' "57:$x"
                  :
                } 2>out
                echo "fd:$?"
                cat out
                echo "iter:$?:$i"
              done
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
            return 3
          }
          ! inner b
          echo "fn:$?:$x"
        }
        outer "$x" b
        exit 3
      ) &
      wait
      echo "wait:$?"
    )
  ;;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
