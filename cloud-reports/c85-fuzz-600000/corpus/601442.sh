x=b
(
  (
    {
      trap 'echo "DEBUG:$?:$x" >&2' DEBUG
      v=$(
        case "$x$1" in
          a*|b*)
            x+=z
            printf '%s\0' "66:$?:$x"
            [[ $x = a* ]]
          ;;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      )
      echo "sub:$?:$v"
      trap - DEBUG
    } >out 2>&1
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    exit 0
  ) &
  wait
  echo "wait:$?"
)
