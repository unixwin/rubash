x=a
{
  read -r v
  {
    outer() {
      local x=$1
      inner() {
        local v=$x
        (
          (
            trap 'echo "RETURN:$?:$x" >&2' RETURN
            printf '%s\0' "5:$x:$1:$#"
            (exit 5)
            trap - RETURN
            exit 0
          ) &
          wait "$!"
          echo "wait:$?"
        )
      }
      ! inner "$x" next
      echo "fn:$?:$x"
    }
    outer a b
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} >>out 2>&1 <<<"in-$x"
echo "fd:$?"
cat out
