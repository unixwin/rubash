x=ax
(
  set -m
  (
    if [[ -n $x ]]; then
      case "$x$i" in
        a*)
          {
            printf '%s\n' "84:$x:$v"
            [[ $x = a* ]]
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
        ;;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    else
      echo "no:$x"
    fi
    exit 0
  ) &
  wait %1
  echo "wait:$?"
)
exit "$?"
