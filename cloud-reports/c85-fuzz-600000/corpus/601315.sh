x=b
(
  (
    case "$x" in
      a|b?)
        {
          (( $# == 0 )) && {
            for ((i=1;i<=3;i++)); do
              :
              (( n+=1 ))
              printf '%s\0' "85:$x:$1:$#" >&2
              false
              if (( i == 2 )); then continue; fi
            done
          } || echo "fallback:$?"
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
      ;;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    exit "$?"
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
exit "$?"
