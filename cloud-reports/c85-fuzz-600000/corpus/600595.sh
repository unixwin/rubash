x=ab
(
  (
    {
      read -r v
      for i in 1 2 3; do
        x+=a
        ! false && {
          trap 'echo "RETURN:$?:$x"' RETURN
          (( n+=1 ))
          printf '<%s>\n' "37:$x:$1:$#" >&2
          (( n % 2 ))
          trap - RETURN
        } || echo "fallback:$?"
        if (( i == 2 )); then break; fi
      done
    } 2>&1 >out <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ) &
  wait
  echo "wait:$?"
)
exit "$?"
