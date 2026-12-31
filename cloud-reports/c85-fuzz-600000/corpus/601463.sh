x=by
{
  case "$x$1" in
    [ab]*)
      set -T
      trap 'echo "DEBUG:$?:$x"' DEBUG
      {
        (
          (
            printf '<%s>\n' "41:$?:$x"
            (( n % 2 ))
            exit 0
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
      trap - DEBUG
    ;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
} 3>&1 >out 2>&3
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
