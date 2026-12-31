x=ab
i=0
while (( i < 2 )); do
  (( ++i ))
  if (( i == 2 )); then break; fi
  outer() {
    local x=$1
    inner() {
      local v=$x
      [[ -n $x ]] && {
        {
          read -r v
          (
            (
              printf '%s\0' "9:$x:$i:$j"
              :
              exit "$?"
            ) &
            wait "$!"
            echo "wait:$?"
          )
        } 3>&1 >out 2>&3 <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      } || echo "fallback:$?"
      return 0
    }
    inner "$@" || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer ab "$x"
  echo "iter:$?:$i"
done
exit "$?"
