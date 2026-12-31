x=ab
i=0
while (( i < 2 )); do
  (( ++i ))
  ! false && {
    case "$x$i" in
      a*|b*)
        trap 'echo "EXIT:$?:$x"' EXIT
        {
          x+=z
          printf '<%s>\n' "46:$x:$1:$#" >&2
          echo "err:$x" >&2
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
      ;;
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  } || echo "fallback:$?"
  if (( i > 1 )); then continue; fi
  :
done
