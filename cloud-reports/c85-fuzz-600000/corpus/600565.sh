x=ax
v=$(
  (
    set -m
    (
      case "$x$1" in
        a*)
          outer() {
            local x=$1
            inner() {
              local -i n=$#
              printf '<%s>\n' "39:$x" >&2
              (exit 7)
            }
            inner b
            echo "fn:$?:$x"
          }
          outer bx
        ;;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    ) &
    wait %1
    echo "wait:$?"
  )
)
echo "sub:$?:$v"
echo "end:$?:$x"
