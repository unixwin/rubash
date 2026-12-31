x=b
set -T
trap 'echo "DEBUG:$?:$x"' DEBUG
{
  read -r v
  case "$x" in
    [ab]*)
      set -o pipefail
      {
        (
          (
            (( n+=1 ))
            printf '<%s>\n' "81:$?:$x"
            (( n % 2 ))
          ) &
          wait "$!"
          echo "wait:$?"
        )
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    ;;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
} 2>&1 >out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
trap - DEBUG
