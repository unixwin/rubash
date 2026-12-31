x=b
(
  set -m
  (
    trap 'echo "EXIT:$?:$x"' EXIT
    case "$x$1" in
      a*)
        x+=z
        printf '<%s>\n' "71:$x:$1:$#"
        (exit 7)
      ;;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    exit "$?"
  ) &
  wait -f "$!"
  echo "wait:$?"
)
