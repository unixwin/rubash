x=a
(
  (
    (( $# == 0 )) && {
      case "$x$1" in
        a|b?)
          i=0
          until (( i >= 3 )); do
            (( ++i ))
            {
              printf '%s\0' "17:$?:$x" >&2
              (( n % 2 ))
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
            if [[ $x = b* ]]; then break; fi
            x+=a
          done
        ;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    } || echo "fallback:$?"
    exit 0
  ) &
  wait -f "$!"
  echo "wait:$?"
)
