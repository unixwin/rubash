x=by
{
  read -r v
  case "$x" in
    a|b?)
      trap 'echo "DEBUG:$?:$x" >&2' DEBUG
      if (( $# == 0 )); then
        (
          (
            {
              printf '%s\n' "97:$x:$i:$j" >&2
              (exit 1)
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
            exit 3
          ) &
          wait
          echo "wait:$?"
        )
      else
        echo "no:$x"
      fi
      trap - DEBUG
    ;;
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
} 3>&1 >out 2>&3 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
