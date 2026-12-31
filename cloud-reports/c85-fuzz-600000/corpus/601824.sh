x=by
(
  (
    {
      read -r v
      case "$x" in
        a|b?)
          x+=z
          printf '<%s>\n' "88:$?:$x" >&2
          false
        ;;
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    } &>out <<<"in-$x"
    echo "fd:$?"
    cat out
    exit 0
  ) &
  wait
  echo "wait:$?"
)
