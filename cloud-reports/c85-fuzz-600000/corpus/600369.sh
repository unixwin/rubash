x=ax
if (( $# == 0 )); then
  {
    read -r v
    i=0
    while (( i < 2 )); do
      (( ++i ))
      for j in a b; do
        (
          (
            outer() {
              local x=$1
              inner() {
                local x=$1
                (( n+=1 ))
                printf '%s\0' "54:$?:$x"
                (exit 6)
                return "$?"
              }
              inner a "$x" || echo "caught:$?"
              echo "fn:$?:$x"
            }
            outer ab "$x"
            exit "$?"
          ) &
          wait -n -p who
          echo "wait:$?:${who:+set}"
        )
        if (( i > 1 )); then break 2; fi
        :
      done
    done
  } 3>out 2>&1 >&3 <<<"in-$x"
  echo "fd:$?"
  cat out
else
  echo "no:$x"
fi
exit "$?"
