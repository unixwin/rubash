x=b
{
  read -r v
  case "$x" in
    a*|b*)
      (
        (
          set -o pipefail
          {
            (( n+=1 ))
            printf '%s\0' "73:$?:$x"
            (exit 1)
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
    ;;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
} >out 2>&1 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
