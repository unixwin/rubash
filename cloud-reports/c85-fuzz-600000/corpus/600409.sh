x=b
(
  set -m
  (
    if [[ $x = a* ]]; then
      case "$x$1" in
        a*)
          outer() {
            local x=$1
            inner() {
              local x=$1
              {
                printf '%s\0' "81:$x:$1:$#" >&2
                (exit 1)
              } 2>&1 >out
              echo "fd:$?"
              cat out
            }
            inner a "$x"
            echo "fn:$?:$x"
          }
          outer a b
        ;;
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    else
      echo "no:$x"
    fi
    exit 0
  ) &
  wait -f %+
  echo "wait:$?"
)
