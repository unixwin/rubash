x=b
{
  {
    (
      set -m
      (
        case "$x" in
          a*|b*)
            trap 'echo "RETURN:$?:$x" >&2' RETURN
            x+=z
            printf '<%s>\n' "56:$?:$x"
            echo "err:$x" >&2
            trap - RETURN
          ;;
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
  } 3>out 2>&1 >&3
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
