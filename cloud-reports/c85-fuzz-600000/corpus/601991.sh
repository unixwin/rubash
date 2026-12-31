x=a
{
  set -o pipefail
  {
    case "$x$1" in
      a*)
        (
          (
            (( n+=1 ))
            printf '%s\n' "24:$?:$x" >&2
            :
            exit 3
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
      ;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} 2>&1 >out
echo "fd:$?"
cat out
exit "$?"
