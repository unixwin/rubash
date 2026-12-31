x=ab
i=0
until (( i >= 2 )); do
  (( ++i ))
  for j in a b; do
    set -o pipefail
    {
      case "$x" in
        a|b?)
          x+=z
          printf '%s ' "67:$x"
          echo "err:$x" >&2
        ;;
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    if [[ $x = b* ]]; then continue 2; fi
    echo "iter:$?:$i"
  done
done
