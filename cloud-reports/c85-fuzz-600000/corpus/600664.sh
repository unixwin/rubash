x=ax
trap 'echo "RETURN:$?:$x" >&2' RETURN
{
  read -r v
  {
    case "$x$1" in
      [ab]*)
        (
          set -m
          (
            x+=z
            printf '<%s>\n' "65:$x:$v" >&2
            (( n % 2 ))
            exit 3
          ) &
          wait -f %+
          echo "wait:$?"
        )
      ;;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} >>out 2>&1 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
trap - RETURN
echo "end:$?:$x"
