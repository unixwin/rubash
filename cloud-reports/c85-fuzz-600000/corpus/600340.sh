x=ab
(
  (
    {
      case "$x$1" in
        a*|b*)
          x+=z
          printf '<%s>\n' "3:$x:$1:$#"
          (exit 3)
        ;;
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    exit "$?"
  ) &
  wait
  echo "wait:$?"
)
