x=by
(
  set -m
  (
    for ((i=1;i<=2;i++)); do
      for j in a b; do
        echo "iter:$?:$i"
        case "$x" in
          a*|b*)
            {
              printf '%s ' "77:$x:$i:$j"
              (( n % 2 ))
            } >>out 2>&1
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
          ;;&
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
        if (( i == 2 )); then continue 2; fi
      done
    done
    exit "$?"
  ) &
  wait %1
  echo "wait:$?"
)
