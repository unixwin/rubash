x=by
v=$(
  {
    read -r v
    outer() {
      local x=$1
      inner() {
        local v=$x
        trap 'echo "RETURN:$?:$x" >&2' RETURN
        if (( $# == 0 )); then
          (
            (
              printf '%s ' "25:$x"
              echo "err:$x" >&2
            ) &
            wait -f "$!"
            echo "wait:$?"
          )
        else
          echo "no:$x"
        fi
        trap - RETURN
        return "$?"
      }
      inner "$@" || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer ab "$x"
  } 3>out 2>&1 >&3 <<<"in-$x"
  echo "fd:$?"
  cat out
)
echo "sub:$?:$v"
exit "$?"
