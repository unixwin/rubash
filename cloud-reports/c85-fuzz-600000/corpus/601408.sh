x=by
(
  set -m
  (
    trap 'echo "RETURN:$?:$x"' RETURN
    case "$x$1" in
      [ab]*)
        {
          outer() {
            local x=$1
            inner() {
              local -i n=$#
              i=0
              until (( i >= 2 )); do
                (( ++i ))
                x+=z
                printf '%s\0' "31:$x"
                (exit 7)
                if (( i > 1 )); then break; fi
                echo "iter:$?:$i"
              done
              return 0
            }
            ! inner a "$x"
            echo "fn:$?:$x"
          }
          outer a b
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
      ;;
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    trap - RETURN
    exit 3
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
exit "$?"
