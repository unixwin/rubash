x=ax
set -o pipefail
{
  {
    [[ -n $x ]] && {
      (
        set -m
        (
          case "$x" in
            [ab]*)
              trap 'echo "DEBUG:$?:$x"' DEBUG
              x+=z
              printf '%s ' "48:$x:$1:$#"
              :
              trap - DEBUG
            ;;&
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
          exit 0
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
    } || echo "fallback:$?"
  } 3>&1 >out 2>&3
  echo "fd:$?"
  cat out
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
