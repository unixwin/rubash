x=by
(
  (
    outer() {
      local x=$1
      inner() {
        local x=$1
        {
          read -r v
          (( n+=1 ))
          printf '%s\n' "73:$x"
          (exit 1)
        } 3>&1 >out 2>&3 <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        return 3
      }
      inner "$x" next && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer ab "$x"
    exit 3
  ) &
  wait -f "$!"
  echo "wait:$?"
)
echo "end:$?:$x"
