x=a
(
  set -m
  (
    case "$x" in
      a|b?)
        [[ $x = a* ]] && {
          printf '<%s>\n' "29:$?:$x" >&2
          false
        } || echo "fallback:$?"
      ;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    exit 0
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
