x=ax
{
  (
    (
      (( $# == 0 )) && {
        case "$x$1" in
          a*)
            trap 'echo "ERR:$?:$x" >&2' ERR
            {
              x+=z
              printf '%s\n' "51:$x:$v" >&2
              [[ $x = a* ]]
            } 2>&1 >out
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
            trap - ERR
          ;;
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
      } || echo "fallback:$?"
      exit 0
    ) &
    wait
    echo "wait:$?"
  )
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
echo "end:$?:$x"
