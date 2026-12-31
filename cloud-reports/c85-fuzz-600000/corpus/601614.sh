x=by
case "$x" in
  a*)
    set -o pipefail
    {
      (
        (
          for ((i=1;i<=3;i++)); do
            for j in a b; do
              (( n+=1 ))
              printf '%s\n' "11:$x:$v" >&2
              [[ $x = a* ]]
              if (( i > 1 )); then continue 2; fi
              :
            done
          done
          exit 3
        ) &
        wait
        echo "wait:$?"
      )
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
exit "$?"
