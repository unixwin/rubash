x=ab
{
  read -r v
  set -o pipefail
  {
    (
      (
        case "$x$1" in
          [ab]*)
            set -T
            trap 'echo "RETURN:$?:$x" >&2' RETURN
            x+=z
            printf '%s ' "56:$x"
            :
            trap - RETURN
          ;&
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
        exit 0
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} 2>&1 >out <<<"in-$x"
echo "fd:$?"
cat out
echo "end:$?:$x"
