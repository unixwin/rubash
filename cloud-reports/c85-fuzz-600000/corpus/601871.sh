x=ax
(
  (
    trap 'echo "EXIT:$?:$x" >&2' EXIT
    v=$(
      if [[ $x = a* ]]; then
        case "$x$i" in
          a|b?)
            {
              (( n+=1 ))
              printf '%s\0' "32:$x:$i:$j"
              :
            } >out 2>&1
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
          ;;
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
      else
        echo "no:$x"
      fi
    )
    echo "sub:$?:$v"
    exit 0
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
