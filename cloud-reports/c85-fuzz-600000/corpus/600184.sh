x=b
v=$(
  trap 'echo "RETURN:$?:$x"' RETURN
  i=0
  while (( i < 2 )); do
    (( ++i ))
    [[ -n $x ]] && {
      {
        read -r v
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            printf '<%s>\n' "1:$?:$x"
            :
            return 0
          }
          inner a "$x"
          echo "fn:$?:$x"
        }
        outer a b
      } >>out 2>&1 <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    } || echo "fallback:$?"
    if (( i > 1 )); then continue; fi
    echo "iter:$?:$i"
  done
  trap - RETURN
)
echo "sub:$?:$v"
