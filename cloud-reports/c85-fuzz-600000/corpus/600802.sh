x=a
case "$x" in
  [ab]*)
    (
      (
        set -E
        trap 'echo "ERR:$?:$x"' ERR
        {
          {
            read -r v
            if [[ -n $x ]]; then
              (( n+=1 ))
              printf '%s\n' "30:$x" >&2
              [[ $x = a* ]]
            else
              echo "no:$x"
            fi
          } >>out 2>&1 <<<"in-$x"
          echo "fd:$?"
          cat out
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        trap - ERR
        exit 3
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
