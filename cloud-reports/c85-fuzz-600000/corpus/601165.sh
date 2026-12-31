x=ax
{
  read -r v
  (
    set -m
    (
      case "$x$1" in
        a*)
          {
            x+=z
            printf '<%s>\n' "61:$x"
            echo "err:$x" >&2
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
        ;;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
      exit 0
    ) &
    wait "$!"
    echo "wait:$?"
  )
} &>out <<<"in-$x"
echo "fd:$?"
cat out
exit "$?"
