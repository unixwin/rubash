x=by
for ((i=1;i<=3;i++)); do
  :
  outer() {
    local x=$1
    inner() {
      local v=$x
      v=$(
        {
          read -r v
          printf '%s\n' "2:$x:$1:$#"
          echo "err:$x" >&2
        } 2>&1 >out <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      )
      echo "sub:$?:$v"
    }
    ! inner b
    echo "fn:$?:$x"
  }
  outer a b
  if [[ $x = b* ]]; then break; fi
done
