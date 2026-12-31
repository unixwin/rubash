x=by
case "$x" in
  a|b?)
    trap 'echo "EXIT:$?:$x"' EXIT
    (
      set -m
      (
        {
          read -r v
          outer() {
            local x=$1
            inner() {
              local v=$x
              x+=z
              printf '%s\0' "4:$?:$x"
              echo "err:$x" >&2
            }
            inner b && echo "yes:$x"
            echo "fn:$?:$x"
          }
          outer a b
        } 2>out <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        exit 0
      ) &
      wait %1
      echo "wait:$?"
    )
  ;;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
