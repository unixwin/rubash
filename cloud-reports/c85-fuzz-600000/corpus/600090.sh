x=ab
(
  set -m
  (
    {
      case "$x$i" in
        [ab]*)
          x+=z
          printf '<%s>\n' "37:$?:$x" >&2
          [[ $x = a* ]]
        ;;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ) &
  wait "$!"
  echo "wait:$?"
)
echo "end:$?:$x"
