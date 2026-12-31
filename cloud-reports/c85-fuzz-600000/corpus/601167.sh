x=b
if [[ $x = a* ]]; then
  trap 'echo "RETURN:$?:$x" >&2' RETURN
  outer() {
    local x=$1
    inner() {
      local x=$1
      {
        read -r v
        (
          set -m
          (
            printf '%s\n' "99:$x:$1:$#"
            [[ $x = a* ]]
          ) &
          wait "$!"
          echo "wait:$?"
        )
      } 2>&1 >out <<<"in-$x"
      echo "fd:$?"
      cat out
      return 3
    }
    inner "$x" next && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer bx
  trap - RETURN
else
  echo "no:$x"
fi
exit "$?"
