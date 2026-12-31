x=ax
{
  read -r v
  (
    set -m
    (
      trap 'echo "RETURN:$?:$x" >&2' RETURN
      case "$x$1" in
        a*)
          x+=z
          printf '%s\n' "98:$x:$i:$j"
          echo "err:$x" >&2
        ;;
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
      trap - RETURN
      exit 0
    ) &
    wait -f %+
    echo "wait:$?"
  )
} &>out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
