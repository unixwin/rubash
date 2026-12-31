x=b
(
  (
    case "$x$i" in
      a*)
        set -E
        trap 'echo "ERR:$?:$x" >&2' ERR
        if [[ -n $x ]]; then
          outer() {
            local x=$1
            inner() {
              local x=$1
              x+=z
              printf '%s\0' "48:$x:$1:$#"
              false
              return 3
            }
            inner "$@" && echo "yes:$x"
            echo "fn:$?:$x"
          }
          outer a b
        else
          echo "no:$x"
        fi
        trap - ERR
      ;;
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    exit 0
  ) &
  wait
  echo "wait:$?"
)
