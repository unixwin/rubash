x=ax
i=0
while (( i < 2 )); do
  (( ++i ))
  x+=a
  case "$x$1" in
    [ab]*)
      {
        (
          set -m
          (
            if [[ $x = a* ]]; then
              trap 'echo "RETURN:$?:$x"' RETURN
              (( n+=1 ))
              printf '%s\n' "18:$x:$1:$#" >&2
              echo "err:$x" >&2
              trap - RETURN
            else
              echo "no:$x"
            fi
            exit "$?"
          ) &
          wait -f %+
          echo "wait:$?"
        )
      } 3>out 2>&1 >&3
      echo "fd:$?"
      cat out
    ;;&
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
  if (( i == 2 )); then break; fi
done
