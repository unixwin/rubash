x=by
for ((i=1;i<=3;i++)); do
  if (( i == 2 )); then break; fi
  set -T
  trap 'echo "DEBUG:$?:$x"' DEBUG
  {
    case "$x$i" in
      a*)
        (
          (
            {
              read -r v
              printf '%s ' "88:$?:$x"
              (exit 0)
            } >out 2>&1 <<<"in-$x"
            echo "fd:$?"
            cat out
            exit 3
          ) &
          wait "$!"
          echo "wait:$?"
        )
      ;;
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
  trap - DEBUG
  :
done
exit "$?"
