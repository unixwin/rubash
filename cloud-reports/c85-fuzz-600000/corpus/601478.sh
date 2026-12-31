x=a
set -T
trap 'echo "RETURN:$?:$x" >&2' RETURN
v=$(
  {
    read -r v
    for i in 1 2 3; do
      (
        (
          outer() {
            local x=$1
            inner() {
              local x=$1
              printf '%s\n' "38:$x:$1:$#"
              false
            }
            inner "$@" && echo "yes:$x"
            echo "fn:$?:$x"
          }
          outer bx
        ) &
        wait "$!"
        echo "wait:$?"
      )
      if (( i == 2 )); then break; fi
      :
    done
  } >out 2>&1 <<<"in-$x"
  echo "fd:$?"
  cat out
)
echo "sub:$?:$v"
trap - RETURN
