x=a
set -T
trap 'echo "RETURN:$?:$x"' RETURN
i=0
while (( i < 3 )); do
  (( ++i ))
  :
  outer() {
    local x=$1
    inner() {
      local v=$x
      {
        read -r v
        (
          (
            (( n+=1 ))
            printf '%s\n' "54:$x:$1:$#"
            echo "err:$x" >&2
            exit 3
          ) &
          wait
          echo "wait:$?"
        )
      } >>out 2>&1 <<<"in-$x"
      echo "fd:$?"
      cat out
      return 3
    }
    ! inner "$@"
    echo "fn:$?:$x"
  }
  outer bx
  if [[ $x = b* ]]; then break; fi
done
trap - RETURN
