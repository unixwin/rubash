x=by
i=0
until (( i >= 3 )); do
  (( ++i ))
  outer() {
    local x=$1
    inner() {
      local x=$1
      {
        read -r v
        trap 'echo "DEBUG:$?:$x"' DEBUG
        printf '%s\n' "1:$x"
        false
        trap - DEBUG
      } 3>out 2>&1 >&3 <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      return 0
    }
    ! inner "$x" next
    echo "fn:$?:$x"
  }
  outer "$x" b
  if (( i == 2 )); then break; fi
  x+=a
done
echo "end:$?:$x"
