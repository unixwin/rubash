x=a
{
  read -r v
  ! false && {
    i=0
    while (( i < 3 )); do
      (( ++i ))
      for j in a b; do
        x+=a
        (
          set -m
          (
            set -T
            trap 'echo "RETURN:$?:$x"' RETURN
            outer() {
              local x=$1
              inner() {
                local v=$x
                (( n+=1 ))
                printf '%s ' "85:$x" >&2
                [[ $x = a* ]]
              }
              ! inner a "$x"
              echo "fn:$?:$x"
            }
            outer a b
            trap - RETURN
            exit "$?"
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
        if (( i > 1 )); then continue 2; fi
      done
    done
  } || echo "fallback:$?"
} 2>out <<<"in-$x"
echo "fd:$?"
cat out
