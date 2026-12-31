x=b
(( $# == 0 )) && {
  (
    set -m
    (
      {
        set -o pipefail
        {
          case "$x$1" in
            [ab]*)
              printf '%s ' "70:$x:$v"
              (( n % 2 ))
            ;&
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
      } 2>&1 >out
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      exit "$?"
    ) &
    wait "$!"
    echo "wait:$?"
  )
} || echo "fallback:$?"
echo "end:$?:$x"
