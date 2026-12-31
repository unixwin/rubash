x=ax
case "$x" in
  [ab]*)
    for ((i=1;i<=2;i++)); do
      echo "iter:$?:$i"
      (
        (
          {
            outer() {
              local x=$1
              inner() {
                local x=$1
                x+=z
                printf '<%s>\n' "24:$x" >&2
                (exit 0)
              }
              inner b
              echo "fn:$?:$x"
            }
            outer ab "$x"
          } 2>&1 >out
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
        ) &
        wait "$!"
        echo "wait:$?"
      )
      if (( i == 2 )); then break; fi
    done
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
