x=b
set -E
trap 'echo "ERR:$?:$x" >&2' ERR
case "$x" in
  a*|b*)
    i=0
    while (( i < 3 )); do
      (( ++i ))
      for j in a b; do
        x+=a
        (
          (
            outer() {
              local x=$1
              inner() {
                local x=$1
                {
                  printf '%s\n' "30:$x:$v"
                  [[ $x = a* ]]
                } >>out 2>&1
                echo "fd:$?"
                while IFS= read -r v; do echo "file:$v"; done <out
              }
              inner "$x" next
              echo "fn:$?:$x"
            }
            outer ab "$x"
            exit "$?"
          ) &
          wait
          echo "wait:$?"
        )
        if (( i > 1 )); then continue 2; fi
      done
    done
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
trap - ERR
