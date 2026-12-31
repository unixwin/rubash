x=ax
if [[ $x = a* ]]; then
  case "$x" in
    [ab]*)
      (
        (
          {
            read -r v
            trap 'echo "DEBUG:$?:$x" >&2' DEBUG
            v=$(
              (( n+=1 ))
              printf '%s ' "53:$?:$x"
              [[ $x = a* ]]
            )
            echo "sub:$?:$v"
            trap - DEBUG
          } >>out 2>&1 <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          exit "$?"
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
    ;;&
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
else
  echo "no:$x"
fi
