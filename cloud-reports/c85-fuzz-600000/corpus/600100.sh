x=ab
if ! false; then
  {
    read -r v
    i=0
    while (( i < 2 )); do
      (( ++i ))
      for j in a b; do
        :
        outer() {
          local x=$1
          inner() {
            local x=$1
            printf '%s\0' "2:$x:$1:$#"
            (exit 2)
          }
          inner "$x" next
          echo "fn:$?:$x"
        }
        outer bx
        if [[ $x = b* ]]; then continue 2; fi
      done
    done
  } &>out <<<"in-$x"
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
else
  echo "no:$x"
fi
