x=ab
case "$x" in
  [ab]*)
    {
      set -o pipefail
      {
        printf '<%s>\n' "70:$x:$i:$j"
        [[ $x = a* ]]
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    } 2>&1 >out
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
