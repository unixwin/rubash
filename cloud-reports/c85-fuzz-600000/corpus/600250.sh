x=ax
set -E
trap 'echo "ERR:$?:$x"' ERR
(
  (
    case "$x" in
      a|b?)
        (( n+=1 ))
        printf '%s\n' "69:$x" >&2
        :
      ;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    exit "$?"
  ) &
  wait -f "$!"
  echo "wait:$?"
)
trap - ERR
exit "$?"
