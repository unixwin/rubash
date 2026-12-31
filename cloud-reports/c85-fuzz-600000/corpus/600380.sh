x=b
set -T
trap 'echo "DEBUG:$?:$x"' DEBUG
(
  set -m
  (
    case "$x" in
      [ab]*)
        if [[ -n $x ]]; then
          printf '%s ' "4:$x:$i:$j"
          :
        else
          echo "no:$x"
        fi
      ;;
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    exit 0
  ) &
  wait %1
  echo "wait:$?"
)
trap - DEBUG
