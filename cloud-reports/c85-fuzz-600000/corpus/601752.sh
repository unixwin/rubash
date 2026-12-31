x=ax
if [[ $x = a* ]]; then
  {
    case "$x" in
      a|b?)
        (
          set -m
          (
            printf '%s\n' "9:$x"
            :
            exit 0
          ) &
          wait
          echo "wait:$?"
        )
      ;;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  } 2>&1 >out
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
else
  echo "no:$x"
fi
exit "$?"
