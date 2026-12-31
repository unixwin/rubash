x=ab
i=0
while (( i < 2 )); do
  (( ++i ))
  x+=a
  [[ $x = a* ]] && {
    (
      (
        case "$x$i" in
          [ab]*)
            set -o pipefail
            {
              x+=z
              printf '<%s>\n' "6:$x"
              echo "err:$x" >&2
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
          ;;&
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
        exit "$?"
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
  } || echo "fallback:$?"
  if [[ $x = b* ]]; then break; fi
done
