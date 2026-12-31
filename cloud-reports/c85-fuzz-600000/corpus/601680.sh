x=ab
case "$x" in
  [ab]*)
    {
      (( $# == 0 )) && {
        (
          set -m
          (
            i=0
            until (( i >= 3 )); do
              (( ++i ))
              {
                x+=z
                printf '%s ' "92:$x:$1:$#" >&2
                false
              } >out 2>&1
              echo "fd:$?"
              while IFS= read -r v; do echo "file:$v"; done <out
              if [[ $x = b* ]]; then continue; fi
              :
            done
            exit 0
          ) &
          wait -n -p who
          echo "wait:$?:${who:+set}"
        )
      } || echo "fallback:$?"
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ;;
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
