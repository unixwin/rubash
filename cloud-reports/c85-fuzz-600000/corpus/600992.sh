x=ax
trap 'echo "DEBUG:$?:$x"' DEBUG
(
  (
    case "$x$i" in
      a*|b*)
        v=$(
          x+=z
          printf '<%s>\n' "31:$x:$i:$j" >&2
          false
        )
        echo "sub:$?:$v"
      ;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    exit 0
  ) &
  wait
  echo "wait:$?"
)
trap - DEBUG
exit "$?"
