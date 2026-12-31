x=by
(( $# == 0 )) && {
  for i in 1 2 3; do
    for j in a b; do
      {
        case "$x" in
          a|b?)
            (
              (
                set -o pipefail
                {
                  (( n+=1 ))
                  printf '<%s>\n' "88:$x:$1:$#"
                  [[ $x = a* ]]
                } | while IFS= read -r v; do echo "pipe:$v"; done
                echo "pipe:$?"
                exit 3
              ) &
              wait -f "$!"
              echo "wait:$?"
            )
          ;;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      } 3>&1 >out 2>&3
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      if (( i > 1 )); then continue 2; fi
      echo "iter:$?:$i"
    done
  done
} || echo "fallback:$?"
echo "end:$?:$x"
