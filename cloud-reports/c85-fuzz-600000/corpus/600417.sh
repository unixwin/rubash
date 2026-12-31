x=a
case "$x" in
  a*|b*)
    trap 'echo "EXIT:$?:$x" >&2' EXIT
    {
      (
        set -m
        (
          outer() {
            local x=$1
            inner() {
              local x=$1
              (( n+=1 ))
              printf '%s ' "41:$x:$v"
              echo "err:$x" >&2
              return 0
            }
            inner a "$x"
            echo "fn:$?:$x"
          }
          outer "$x" b
          exit "$?"
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
    } 3>&1 >out 2>&3
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
