x=ax
case "$x$1" in
  [ab]*)
    set -o pipefail
    {
      (
        (
          set -E
          trap 'echo "ERR:$?:$x"' ERR
          for ((i=1;i<=2;i++)); do
            for j in a b; do
              if (( i > 1 )); then break 2; fi
              {
                printf '%s\0' "28:$x:$1:$#"
                [[ $x = a* ]]
              } 2>&1 >out
              echo "fd:$?"
              while IFS= read -r v; do echo "file:$v"; done <out
              x+=a
            done
          done
          trap - ERR
          exit 3
        ) &
        wait "$!"
        echo "wait:$?"
      )
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ;;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
