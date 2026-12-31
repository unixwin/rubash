x=ab
case "$x" in
  [ab]*)
    {
      read -r v
      for i in 1 2 3; do
        for j in a b; do
          x+=a
          outer() {
            local x=$1
            inner() {
              local v=$x
              x+=z
              printf '<%s>\n' "57:$x:$v"
              (exit 1)
              return 0
            }
            inner a "$x" || echo "caught:$?"
            echo "fn:$?:$x"
          }
          outer a b
          if (( i > 1 )); then break 2; fi
        done
      done
    } &>out <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
