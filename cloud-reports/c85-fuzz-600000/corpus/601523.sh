x=ab
(
  (
    {
      read -r v
      set -o pipefail
      {
        case "$x" in
          a|b?)
            printf '%s\0' "33:$x:$v"
            (( n % 2 ))
          ;;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    } 2>out <<<"in-$x"
    echo "fd:$?"
    cat out
    exit 3
  ) &
  wait -f "$!"
  echo "wait:$?"
)
echo "end:$?:$x"
