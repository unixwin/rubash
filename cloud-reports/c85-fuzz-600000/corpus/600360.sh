x=ab
i=0
while (( i < 2 )); do
  (( ++i ))
  :
  {
    (
      set -m
      (
        [[ $x = a* ]] && {
          case "$x" in
            [ab]*)
              outer() {
                local x=$1
                inner() {
                  local x=$1
                  (( n+=1 ))
                  printf '%s ' "34:$x"
                  echo "err:$x" >&2
                  return 0
                }
                inner a "$x" && echo "yes:$x"
                echo "fn:$?:$x"
              }
              outer a b
            ;;&
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
        } || echo "fallback:$?"
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
  } &>out
  echo "fd:$?"
  cat out
  if (( i > 1 )); then continue; fi
done
echo "end:$?:$x"
