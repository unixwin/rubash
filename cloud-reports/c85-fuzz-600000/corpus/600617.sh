x=ab
case "$x$i" in
  [ab]*)
    for ((i=1;i<=2;i++)); do
      for j in a b; do
        if [[ $x = b* ]]; then continue 2; fi
        set -T
        trap 'echo "DEBUG:$?:$x"' DEBUG
        {
          printf '%s ' "97:$x" >&2
          false
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        trap - DEBUG
        echo "iter:$?:$i"
      done
    done
  ;;
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
